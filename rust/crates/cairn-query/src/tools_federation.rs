//! Federated search across every registered workspace store.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::OptionalExtension;

use crate::tools_search::{
    EffectiveBackend, SemanticEnv, SemanticMatch, SymbolRow, cairn_home, embed_query, rrf_fuse,
    search_symbols, semantic_env, semantic_search_with_vec,
};

/// One aggregated federated outcome.
pub struct FederatedResult {
    /// (hit, owning workspace path) — attribution rides beside the match.
    pub hits: Vec<(SemanticMatch, String)>,
    pub dropped: Vec<String>,
    pub states: Vec<(String, String)>,
    /// Per-store error messages for dropped stores whose failure carried detail.
    pub errors: Vec<(String, String)>,
}

/// `(workspace_path, store_key)` pairs, workspace-sorted; the shared loader
/// drops registry entries whose key is not a canonical store key.
fn iter_stores() -> Vec<(String, String)> {
    cairn_store::paths::load_registry().into_iter().collect()
}

/// `missing` / `unindexed` / `ok` from the filesystem alone.
pub fn classify_store(home: &Path, db: &Path) -> &'static str {
    if !home.is_dir() {
        return "missing";
    }
    if !db.is_file() {
        return "unindexed";
    }
    "ok"
}

/// One `search_symbols` row shaped like a semantic_search bm25 hit.
fn lexical_hit(row: &SymbolRow) -> SemanticMatch {
    SemanticMatch {
        id: row.id.clone(),
        kind: row.kind.clone(),
        name: row.name.clone(),
        qualified_name: row.qualified_name.clone(),
        file_path: row.file_path.clone(),
        repo: row.repo.clone(),
        score: 0.0,
        provenance: "bm25".to_string(),
        reranked: false,
        chunk: String::new(),
    }
}

/// One store's ranked hits: semantic when it carries embeddings, else BM25-only.
fn search_store(
    db: &Path,
    query: &str,
    limit: usize,
    env: &SemanticEnv,
    cached_vec: &mut Option<Result<(Vec<u8>, usize), String>>,
) -> Result<Vec<SemanticMatch>, String> {
    let conn = cairn_store::conn::open_read_only(db).map_err(|e| e.to_string())?;
    let has_embeddings = match if env.backend == EffectiveBackend::Unavailable {
        conn.query_row("SELECT 1 FROM embeddings LIMIT 1", [], |_| Ok(()))
            .optional()
    } else {
        conn.query_row(
            "SELECT 1 FROM embeddings WHERE model = ? LIMIT 1",
            [&env.model],
            |_| Ok(()),
        )
        .optional()
    } {
        Ok(row) => row.is_some(),
        // Minimal graph stores without an embeddings table still answer BM25.
        Err(e) if e.to_string().contains("no such table: embeddings") => false,
        Err(e) => return Err(e.to_string()),
    };
    if has_embeddings {
        if env.backend == EffectiveBackend::Unavailable {
            return Err("embedding backend unavailable".to_string());
        }
        let embedded = cached_vec
            .get_or_insert_with(|| embed_query(env, query))
            .clone();
        let q_vec = match embedded {
            Ok(q_vec) => q_vec,
            Err(reason) => return Err(format!("embedding query failed: {reason}")),
        };
        return Ok(semantic_search_with_vec(
            &conn,
            query,
            limit,
            0.3,
            env,
            Ok(q_vec),
        ));
    }
    let rows = search_symbols(&conn, query, None, limit as i64).map_err(|e| e.to_string())?;
    Ok(rows.iter().map(lexical_hit).collect())
}

/// Walk every registered store and return the rank-fused, workspace-attributed
/// hits; `limit` is applied to the fused ranking.
pub fn federated_search_data(query: &str, limit: usize) -> Result<FederatedResult, String> {
    let Some(home) = cairn_home() else {
        return Ok(FederatedResult {
            hits: vec![],
            dropped: vec![],
            states: vec![],
            errors: vec![],
        });
    };
    let mut rankings: Vec<Vec<String>> = Vec::new();
    let mut hits_by_doc: HashMap<String, (SemanticMatch, String)> = HashMap::new();
    let mut result = FederatedResult {
        hits: vec![],
        dropped: vec![],
        states: vec![],
        errors: vec![],
    };
    let mut resolved_env: Option<SemanticEnv> = None;
    let mut cached_vec: Option<Result<(Vec<u8>, usize), String>> = None;
    for (ws_path, key) in iter_stores() {
        let store_home: PathBuf = home.join(&key);
        let db = store_home.join(".kg");
        let state = classify_store(&store_home, &db);
        if state != "ok" {
            result.states.push((ws_path.clone(), state.to_string()));
            result.dropped.push(ws_path);
            continue;
        }
        let env = resolved_env.get_or_insert_with(|| semantic_env(None));
        let store_hits = match search_store(&db, query, limit, env, &mut cached_vec) {
            Ok(hits) => hits,
            Err(message) => {
                let state = if message.contains("no such table") || message.contains("schema") {
                    "schema_mismatch"
                } else if message.contains("locked") || message.contains("busy") {
                    "locked"
                } else {
                    "error"
                };
                result.states.push((ws_path.clone(), state.to_string()));
                result.errors.push((ws_path.clone(), message));
                result.dropped.push(ws_path);
                continue;
            }
        };
        result.states.push((ws_path.clone(), "ok".to_string()));
        let mut ranking = Vec::new();
        for hit in store_hits {
            let dir_name = store_home
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let doc_id = format!("{dir_name}:{}", hit.id);
            ranking.push(doc_id.clone());
            hits_by_doc.insert(doc_id, (hit, ws_path.clone()));
        }
        rankings.push(ranking);
    }
    for (doc_id, fused_score) in rrf_fuse(&rankings, 60) {
        if let Some((hit, workspace)) = hits_by_doc.get_mut(&doc_id) {
            let mut hit = hit.clone();
            hit.score = (fused_score * 10_000.0).round() / 10_000.0;
            result.hits.push((hit, workspace.clone()));
        }
    }
    result.hits.truncate(limit);
    Ok(result)
}

/// `federated_search`: rank-fused hits attributed per workspace; unavailable
/// stores are named, never fatal.
pub fn federated_search_text(query: &str, limit: i64) -> Result<String, String> {
    let limit = limit.clamp(1, 1000) as usize;
    if query.trim().is_empty() {
        return Ok(
            "Query must not be empty. Pass a natural-language phrase, e.g. \
             federated_search(\"where do we handle retries\")."
                .to_string(),
        );
    }
    let result = federated_search_data(query, limit)?;
    let ok_count = result
        .states
        .iter()
        .filter(|(_, state)| state == "ok")
        .count();
    let mut out = vec![format!(
        "=== federated_search: \"{query}\" ({} hit(s) from {ok_count}/{} store(s)) ===",
        result.hits.len(),
        result.states.len()
    )];
    for (hit, workspace) in &result.hits {
        let short = hit.file_path.rsplit('/').next().unwrap_or("");
        out.push(format!(
            "  [{} {:.4}] {} {}  ({short})  [{}]  @ {workspace}",
            hit.provenance,
            hit.score,
            hit.kind,
            hit.qualified_name.as_deref().unwrap_or(&hit.name),
            hit.repo,
        ));
    }
    if result.states.is_empty() {
        out.push(String::new());
        out.push(
            "No workspace stores are registered. Run `cairn init` once inside \
             each workspace to register its store, then retry."
                .to_string(),
        );
    } else {
        if !result.dropped.is_empty() {
            out.push(String::new());
            out.push(format!(
                "Unavailable stores ({}) -- named, not searched:",
                result.dropped.len()
            ));
            for ws in &result.dropped {
                let state = result
                    .states
                    .iter()
                    .find(|(w, _)| w == ws)
                    .map(|(_, s)| s.as_str())
                    .unwrap_or("unknown");
                let detail = result
                    .errors
                    .iter()
                    .find(|(w, _)| w == ws)
                    .map(|(_, msg)| msg.as_str());
                match detail {
                    Some(msg) if !msg.is_empty() => out.push(format!("  {ws} ({state}): {msg}")),
                    _ => out.push(format!("  {ws} ({state})")),
                }
            }
        }
        if result.hits.is_empty() {
            out.push(String::new());
            out.push(
                "No matches across the searched stores. Try search_symbols on \
                 the specific store for a lexical match, or rephrase with \
                 more specific terms."
                    .to_string(),
            );
        }
    }
    Ok(out.join("\n"))
}
