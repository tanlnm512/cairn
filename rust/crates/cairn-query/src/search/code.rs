//! Code layer: the symbol keyword and vector rankings, hit details and the rerank stage.

use std::collections::{HashMap, HashSet};

use rusqlite::Connection;

use super::fuse::Fused;
use super::{CodeHit, Gathered, Item, LayerCtx, ListName};
use crate::tools_flow::Translation;
use crate::tools_search::{
    SemanticEnv, SemanticMatch, SymbolRow, dense_symbols, keyword_symbols, rerank_symbols,
};

/// One symbol found by a code ranking.
pub(super) struct Symbol {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub qualified_name: Option<String>,
    pub file_path: String,
    pub line: Option<i64>,
    pub repo: String,
    pub chunk: String,
}

pub(super) fn hit_id(symbol_id: &str) -> String {
    format!("sym:{symbol_id}")
}

/// Whether the store holds any symbol vector for `env`'s model.
pub(super) fn vectors_exist(conn: &Connection, env: &SemanticEnv) -> bool {
    conn.query_row(
        "SELECT 1 FROM embeddings WHERE model = ? LIMIT 1",
        [&env.model],
        |_| Ok(()),
    )
    .is_ok()
}

/// Symbols whose names match the query; those its business terms stand for come first.
fn keyword_rows(ctx: &LayerCtx<'_>, kind: Option<&str>) -> Result<Vec<SymbolRow>, rusqlite::Error> {
    let mut patterns = ctx
        .translation
        .map(Translation::patterns)
        .unwrap_or_default();
    patterns.push(ctx.request.query.clone());
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    for pattern in patterns {
        let matched = keyword_symbols(ctx.conn, &pattern, kind, ctx.pool as i64)?;
        rows.extend(matched.into_iter().filter(|r| seen.insert(r.id.clone())));
    }
    if let Some(translation) = ctx.translation {
        rows.sort_by_key(|row| std::cmp::Reverse(translation.coverage(&row.name)));
    }
    rows.truncate(ctx.pool);
    Ok(rows)
}

/// Add the code keyword and vector lists the mode asks for.
pub(super) fn gather(ctx: &LayerCtx<'_>, out: &mut Gathered) {
    let kind = ctx.request.kind.as_deref();
    if ctx.request.mode.uses_keyword() {
        match keyword_rows(ctx, kind) {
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
                            chunk: String::new(),
                        };
                        (hit_id(&symbol.id), Item::Symbol(symbol))
                    })
                    .collect(),
            ),
            Err(e) => out.layer_unavailable("code", &e.to_string()),
        }
    }
    if let Some(query_vec) = ctx.query_vec {
        let matches = dense_symbols(
            ctx.conn,
            ctx.env,
            Ok(query_vec),
            ctx.request.threshold,
            ctx.pool,
        );
        out.add(
            ListName::Vector,
            matches
                .into_iter()
                .filter(|m| kind.is_none_or(|k| m.kind == k))
                .map(|m| {
                    let symbol = Symbol {
                        id: m.id,
                        kind: m.kind,
                        name: m.name,
                        qualified_name: m.qualified_name,
                        file_path: m.file_path,
                        line: None,
                        repo: m.repo,
                        chunk: m.chunk,
                    };
                    (hit_id(&symbol.id), Item::Symbol(symbol))
                })
                .collect(),
        );
    }
}

/// Reorder fused code hits through the cross-encoder stage when the env
/// enables it; an unavailable reranker keeps the fused order and scores.
pub(super) fn rerank(
    query: &str,
    fused: Vec<Fused>,
    items: &HashMap<String, Item>,
    limit: usize,
    env: &SemanticEnv,
) -> Vec<Fused> {
    if !env.rerank_on {
        return fused;
    }
    let candidates: Vec<SemanticMatch> = fused
        .iter()
        .filter_map(|entry| match items.get(&entry.key) {
            Some(Item::Symbol(symbol)) => Some(SemanticMatch {
                id: entry.key.clone(),
                kind: symbol.kind.clone(),
                name: symbol.name.clone(),
                qualified_name: symbol.qualified_name.clone(),
                file_path: symbol.file_path.clone(),
                repo: symbol.repo.clone(),
                score: entry.score,
                provenance: String::new(),
                reranked: false,
                chunk: symbol.chunk.clone(),
            }),
            _ => None,
        })
        .collect();
    let reranked = rerank_symbols(query, candidates, limit, env, true);
    if !reranked.first().is_some_and(|m| m.reranked) {
        return fused;
    }
    let mut by_key: HashMap<String, Fused> =
        fused.into_iter().map(|f| (f.key.clone(), f)).collect();
    reranked
        .into_iter()
        .filter_map(|m| {
            let mut entry = by_key.remove(&m.id)?;
            entry.score = m.score;
            Some(entry)
        })
        .collect()
}

/// The hit details of one symbol; a vector-only hit reads its line from the store.
pub(super) fn finish(conn: &Connection, symbol: Symbol) -> (String, String, CodeHit) {
    let line = symbol.line.or_else(|| {
        conn.query_row(
            "SELECT line_start FROM symbols WHERE id = ?",
            [&symbol.id],
            |row| row.get::<_, Option<i64>>(0),
        )
        .ok()
        .flatten()
    });
    let display_name = symbol
        .qualified_name
        .clone()
        .unwrap_or_else(|| symbol.name.clone());
    let title = format!("{} {display_name}", symbol.kind);
    let location = match line {
        Some(line) => format!("{}:{line}  [{}]", symbol.file_path, symbol.repo),
        None => format!("{}  [{}]", symbol.file_path, symbol.repo),
    };
    let hit = CodeHit {
        symbol_id: symbol.id,
        kind: symbol.kind,
        name: symbol.name,
        qualified_name: symbol.qualified_name,
        file_path: symbol.file_path,
        line,
        repo: symbol.repo,
        neighbors: None,
    };
    (title, location, hit)
}
