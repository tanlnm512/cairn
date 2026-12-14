//! Search-family tools: `search_symbols` (FTS5 bm25 + LIKE fallback) and `semantic_search` (fusion pipeline).

use std::collections::{HashMap, HashSet};

use rusqlite::Connection;

pub use cairn_embed::*;

// --- lexical: FTS5 bm25 with the LIKE fallback ------------------------------

/// Shown rows before the "... and N more" truncation line.
const SHOWN: usize = 50;

/// Primitive result cap (100 rows).
const SEARCH_LIMIT: i64 = 100;

/// One `search_symbols` result row.
#[derive(Clone)]
pub struct SymbolRow {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub qualified_name: Option<String>,
    pub file_path: String,
    pub line_start: Option<i64>,
    pub repo: String,
}

fn row_symbol(row: &rusqlite::Row<'_>) -> rusqlite::Result<SymbolRow> {
    Ok(SymbolRow {
        id: row.get("id")?,
        kind: row.get("kind")?,
        name: row.get("name")?,
        qualified_name: row.get("qualified_name")?,
        file_path: row.get("file_path")?,
        line_start: row.get("line_start")?,
        repo: row.get("repo")?,
    })
}

/// True iff `pattern` is a pure single-trailing-wildcard token (`"Api*"`).
pub fn is_fts_prefix_pattern(pattern: &str) -> bool {
    let p = pattern.trim();
    let Some(stripped) = p.strip_suffix('*') else {
        return false;
    };
    let token = stripped.trim();
    !token.is_empty() && token.chars().all(char::is_alphanumeric)
}

fn is_trailing_wildcard_only(pattern: &str) -> bool {
    let p = pattern.trim();
    p.strip_suffix('*')
        .is_some_and(|rest| !rest.is_empty() && !rest.contains('*'))
}

/// Convert a user pattern into an FTS5 MATCH query; `None` selects the LIKE path.
pub fn pattern_to_fts(pattern: &str) -> Option<String> {
    let p = pattern.trim();
    if p.is_empty() {
        return None;
    }
    if is_fts_prefix_pattern(p) {
        return Some(format!(
            "{}*",
            p.strip_suffix('*').expect("suffix checked").trim()
        ));
    }
    let cleaned: String = p
        .chars()
        .map(|c| if c == '*' || c == '%' { ' ' } else { c })
        .collect();
    let tokens: Vec<&str> = cleaned
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();
    if tokens.is_empty() {
        return None;
    }
    Some(format!("\"{}\"*", tokens.join(" ")))
}

fn fts_rows(
    conn: &Connection,
    fts_query: &str,
    kind: Option<&str>,
    limit: i64,
) -> Result<Vec<SymbolRow>, rusqlite::Error> {
    let mut sql = String::from(
        "SELECT s.id, s.kind, s.name, s.qualified_name, s.line_start, \
         f.path AS file_path, f.repo_id AS repo, \
         bm25(symbols_fts) AS rank \
         FROM symbols_fts \
         JOIN symbols s ON s.rowid = symbols_fts.rowid \
         JOIN files f ON s.file_id = f.id \
         WHERE symbols_fts MATCH ?",
    );
    if kind.is_some() {
        sql.push_str(" AND s.kind = ?");
    }
    sql.push_str(" ORDER BY rank LIMIT ?");
    let mut stmt = conn.prepare(&sql)?;
    let map = |row: &rusqlite::Row<'_>| row_symbol(row);
    let rows = match kind {
        Some(k) => stmt.query_map(rusqlite::params![fts_query, k, limit], map)?,
        None => stmt.query_map(rusqlite::params![fts_query, limit], map)?,
    };
    rows.collect()
}

fn like_rows(
    conn: &Connection,
    pattern: &str,
    kind: Option<&str>,
    limit: i64,
) -> Result<Vec<SymbolRow>, rusqlite::Error> {
    let escaped: Vec<String> = pattern
        .split('*')
        .map(|segment| {
            segment
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        })
        .collect();
    let mut sql_pattern = escaped.join("%");
    if !pattern.contains('*') {
        sql_pattern = format!("%{sql_pattern}%");
    } else if !is_trailing_wildcard_only(pattern) {
        if !sql_pattern.starts_with('%') {
            sql_pattern.insert(0, '%');
        }
        if !sql_pattern.ends_with('%') {
            sql_pattern.push('%');
        }
    }
    let sql = if kind.is_some() {
        "SELECT s.id, s.kind, s.name, s.qualified_name, s.line_start, \
         f.path AS file_path, f.repo_id AS repo \
         FROM symbols s JOIN files f ON s.file_id = f.id \
         WHERE s.name LIKE ? ESCAPE '\\' AND s.kind = ? \
         ORDER BY s.name LIMIT ?"
    } else {
        "SELECT s.id, s.kind, s.name, s.qualified_name, s.line_start, \
         f.path AS file_path, f.repo_id AS repo \
         FROM symbols s JOIN files f ON s.file_id = f.id \
         WHERE s.name LIKE ? ESCAPE '\\' \
         ORDER BY s.name LIMIT ?"
    };
    let mut stmt = conn.prepare(sql)?;
    let map = |row: &rusqlite::Row<'_>| row_symbol(row);
    let rows = match kind {
        Some(k) => stmt.query_map(rusqlite::params![sql_pattern, k, limit], map)?,
        None => stmt.query_map(rusqlite::params![sql_pattern, limit], map)?,
    };
    rows.collect()
}

/// Search symbols by name/docstring, ranked by bm25, with the LIKE fallback and
/// non-prefix LIKE merge.
pub fn search_symbols(
    conn: &Connection,
    pattern: &str,
    kind: Option<&str>,
    limit: i64,
) -> Result<Vec<SymbolRow>, rusqlite::Error> {
    let Some(fts_query) = pattern_to_fts(pattern) else {
        return like_rows(conn, pattern, kind, limit);
    };
    let mut rows = match fts_rows(conn, &fts_query, kind, limit) {
        Ok(rows) => rows,
        // FTS unavailable or malformed query: degrade to the unranked LIKE scan.
        Err(_) => return like_rows(conn, pattern, kind, limit),
    };
    if !is_fts_prefix_pattern(pattern) && (rows.len() as i64) < limit {
        let mut seen: HashSet<String> = rows.iter().map(|r| r.id.clone()).collect();
        for r in like_rows(conn, pattern, kind, limit)? {
            let id = r.id.clone();
            if seen.insert(id) {
                rows.push(r);
                if rows.len() as i64 >= limit {
                    break;
                }
            }
        }
    }
    Ok(rows)
}

/// Render the `search_symbols` prose response.
pub fn render_search_symbols(pattern: &str, rows: &[SymbolRow]) -> String {
    let total = rows.len();
    if total == 0 {
        return format!(
            "No symbols matching '{pattern}'. The token may not be indexed or \
             may use different casing/wording. Try a broader pattern (fewer \
             characters, a leading wildcard), or semantic_search(\"{pattern}\") \
             to match by meaning."
        );
    }
    let mut out = format!("{total} symbols matching '{pattern}':");
    for s in rows.iter().take(SHOWN) {
        // A NULL line_start renders as "None".
        let line = s
            .line_start
            .map(|l| l.to_string())
            .unwrap_or_else(|| "None".to_string());
        out.push_str(&format!(
            "\n  {} {}  {}:{}  ({})",
            s.kind, s.name, s.file_path, line, s.repo
        ));
    }
    if total > SHOWN {
        out.push_str(&format!("\n  ... and {} more", total - SHOWN));
    }
    out
}

/// Tool-boundary `search_symbols`: primitive run at its default limit, then rendered.
pub fn search_symbols_response(conn: &Connection, pattern: &str, kind: Option<&str>) -> String {
    match search_symbols(conn, pattern, kind, SEARCH_LIMIT) {
        Ok(rows) => render_search_symbols(pattern, &rows),
        Err(_) => render_search_symbols(pattern, &[]),
    }
}

/// Render `search_symbols` grouped by `(repo, file_path)` for compact token output.
pub fn render_search_symbols_compact(pattern: &str, rows: &[SymbolRow]) -> String {
    let total = rows.len();
    if total == 0 {
        return render_search_symbols(pattern, rows);
    }
    let mut grouped: std::collections::BTreeMap<(&str, &str), Vec<&SymbolRow>> =
        std::collections::BTreeMap::new();
    for s in rows.iter().take(SHOWN) {
        grouped.entry((&s.repo, &s.file_path)).or_default().push(s);
    }
    let mut out = format!("{total} symbols matching '{pattern}':");
    for ((repo, file_path), items) in grouped {
        out.push_str(&format!("\n[{repo}] {file_path}:"));
        for s in items {
            let line = s
                .line_start
                .map(|l| l.to_string())
                .unwrap_or_else(|| "None".to_string());
            out.push_str(&format!("\n  {} {} :{line}", s.kind, s.name));
        }
    }
    if total > SHOWN {
        out.push_str(&format!("\n  ... and {} more", total - SHOWN));
    }
    out
}

/// Tool-boundary `search_symbols` rendered grouped by file for compact token output.
pub fn search_symbols_response_compact(
    conn: &Connection,
    pattern: &str,
    kind: Option<&str>,
) -> String {
    match search_symbols(conn, pattern, kind, SEARCH_LIMIT) {
        Ok(rows) => render_search_symbols_compact(pattern, &rows),
        Err(_) => render_search_symbols(pattern, &[]),
    }
}

/// Wrapper text shown when the store carries no embeddings for the model.
pub fn empty_index_hint() -> String {
    let mismatches = last_dim_mismatch();
    if mismatches > 0 {
        return format!(
            "Semantic index has {mismatches} vector(s) whose model/dimension does \
             not match the query — the index was embedded under a different backend \
             or model. Re-run `cairn embed` with the current backend to re-index."
        );
    }
    "Semantic index is empty. Run `cairn embed` once to index the \
     corpus (build-time, ~1-2 min for 50k symbols), then retry \
     this query. Embedding is not done lazily during search to \
     avoid write-lock contention with the running server."
        .to_string()
}

// --- cosine scan + RRF -------------------------------------------------------

/// Rank `(vec, dim)` rows by cosine to `q_blob`; returns `(score, row index)`
/// descending and stable, skipping dim-mismatched, malformed, zero-norm rows.
pub fn cosine_scan(
    q_blob: &[u8],
    q_dim: usize,
    rows: &[(Vec<u8>, i64)],
    threshold: f64,
) -> Vec<(f64, usize)> {
    cosine_scan_with_mismatches(q_blob, q_dim, rows, threshold).0
}

/// The scan plus a count of rows skipped for model/dimension mismatch.
pub fn cosine_scan_with_mismatches(
    q_blob: &[u8],
    q_dim: usize,
    rows: &[(Vec<u8>, i64)],
    threshold: f64,
) -> (Vec<(f64, usize)>, usize) {
    let q = decode_f32s(q_blob);
    let q_norm = l2_norm(&q);
    if q_norm == 0.0 {
        return (Vec::new(), 0);
    }
    let q_unit: Vec<f64> = q
        .iter()
        .map(|x| f64::from(*x) / f64::from(q_norm))
        .collect();
    let blob_size = q_dim * 4;
    let mut scored: Vec<(f64, usize)> = Vec::new();
    let mut dim_mismatches = 0usize;
    for (index, (vec_blob, dim)) in rows.iter().enumerate() {
        if *dim != q_dim as i64 || vec_blob.len() != blob_size {
            dim_mismatches += 1;
            continue;
        }
        let v = decode_f32s(vec_blob);
        let vn = l2_norm(&v);
        if vn == 0.0 {
            continue;
        }
        let dot: f64 = q_unit
            .iter()
            .zip(v.iter())
            .map(|(a, b)| *a * f64::from(*b))
            .sum();
        let score = dot / f64::from(vn);
        if score >= threshold {
            scored.push((score, index));
        }
    }
    scored.sort_by(|(a, _), (b, _)| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
    (scored, dim_mismatches)
}

fn decode_f32s(blob: &[u8]) -> Vec<f32> {
    blob.as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect()
}

fn l2_norm(v: &[f32]) -> f32 {
    v.iter().map(|x| x * x).sum::<f32>().sqrt()
}

thread_local! {
    /// Rows the last brute scan skipped for model/dimension mismatch.
    static LAST_DIM_MISMATCH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The mismatch count of the most recent brute scan (0 = none): the caller's
/// "index empty" message turns into a model/dim hint when it is non-zero.
pub fn last_dim_mismatch() -> usize {
    LAST_DIM_MISMATCH.with(|c| c.get())
}

thread_local! {
    /// Why the most recent dense retrieval could not embed its query.
    static LAST_DENSE_ERROR: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
}

/// The query-embedding failure of the most recent dense retrieval; reading clears it.
pub fn take_dense_error() -> Option<String> {
    LAST_DENSE_ERROR.with(|cell| cell.borrow_mut().take())
}

/// Reciprocal Rank Fusion: score desc, doc-id ascending on ties.
pub fn rrf_fuse(rankings: &[Vec<String>], k: i64) -> Vec<(String, f64)> {
    let mut scores: HashMap<String, f64> = HashMap::new();
    for ranking in rankings {
        for (position, doc_id) in ranking.iter().enumerate() {
            if doc_id.is_empty() {
                continue;
            }
            *scores.entry(doc_id.clone()).or_insert(0.0) += 1.0 / (k + position as i64 + 1) as f64;
        }
    }
    let mut fused: Vec<(String, f64)> = scores.into_iter().collect();
    fused.sort_by(|(id_a, score_a), (id_b, score_b)| {
        score_b
            .partial_cmp(score_a)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| id_a.cmp(id_b))
    });
    fused
}

fn round4(x: f64) -> f64 {
    (x * 10_000.0).round_ties_even() / 10_000.0
}

// --- semantic pipeline -------------------------------------------------------

/// One semantic-search match (a `matches` entry).
#[derive(Clone)]
pub struct SemanticMatch {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub qualified_name: Option<String>,
    pub file_path: String,
    pub repo: String,
    pub score: f64,
    pub provenance: String,
    pub reranked: bool,
    pub chunk: String,
}

struct BruteRow {
    symbol_id: String,
    vec: Vec<u8>,
    chunk: String,
    dim: i64,
    name: String,
    kind: String,
    qualified_name: Option<String>,
    file_path: String,
    repo: String,
}

fn brute_rows(conn: &Connection, model: &str, cap: i64) -> Vec<BruteRow> {
    let sql = "SELECT e.symbol_id, e.vec, e.chunk, e.dim, \
               s.name, s.kind, s.qualified_name, f.path AS file_path, f.repo_id AS repo \
               FROM embeddings e \
               JOIN symbols s ON e.symbol_id = s.id \
               JOIN files f ON s.file_id = f.id \
               WHERE e.model = ? \
               LIMIT ?";
    let Ok(mut stmt) = conn.prepare(sql) else {
        return Vec::new();
    };
    stmt.query_map(rusqlite::params![model, cap], |row| {
        Ok(BruteRow {
            symbol_id: row.get("symbol_id")?,
            vec: row.get("vec")?,
            chunk: row.get::<_, Option<String>>("chunk")?.unwrap_or_default(),
            dim: row.get("dim")?,
            name: row.get("name")?,
            kind: row.get("kind")?,
            qualified_name: row.get("qualified_name")?,
            file_path: row.get("file_path")?,
            repo: row.get("repo")?,
        })
    })
    .map_or(Vec::new(), |rows| rows.filter_map(|r| r.ok()).collect())
}

type MatchMeta = (String, String, Option<String>, String, String, String);

/// Thresholded best-score candidates from ANN hits, in first-hit order.
fn candidates_from_ann_hits(
    conn: &Connection,
    model: &str,
    ann_hits: &[(String, f64)],
    threshold: f64,
) -> Vec<SemanticMatch> {
    // A symbol qualifies once, at its best threshold-passing score, in
    // first-hit insertion order.
    let mut order: Vec<String> = Vec::new();
    let mut best: HashMap<String, f64> = HashMap::new();
    for (symbol_id, score) in ann_hits {
        if !best.contains_key(symbol_id) {
            order.push(symbol_id.clone());
        }
        let slot = best.entry(symbol_id.clone()).or_insert(f64::MIN);
        if *score > *slot {
            *slot = *score;
        }
    }
    let ids: Vec<(String, f64)> = order
        .into_iter()
        .filter_map(|id| {
            let score = best[&id];
            (score >= threshold).then_some((id, score))
        })
        .collect();
    if ids.is_empty() {
        return Vec::new();
    }
    const IN_CHUNK: usize = 900;
    let mut metadata: HashMap<String, MatchMeta> = HashMap::with_capacity(ids.len());
    for chunk in ids.chunks(IN_CHUNK) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let mut params: Vec<&str> = chunk.iter().map(|(id, _)| id.as_str()).collect();
        params.push(model);
        let sql = format!(
            "SELECT e.symbol_id, e.chunk, \
             s.name, s.kind, s.qualified_name, f.path AS file_path, f.repo_id AS repo \
             FROM embeddings e \
             JOIN symbols s ON e.symbol_id = s.id \
             JOIN files f ON s.file_id = f.id \
             WHERE e.symbol_id IN ({placeholders}) AND e.model = ?"
        );
        let Ok(mut stmt) = conn.prepare(&sql) else {
            continue;
        };
        let rows = stmt
            .query_map(rusqlite::params_from_iter(params), |row| {
                Ok((
                    row.get::<_, String>("symbol_id")?,
                    row.get::<_, String>("name")?,
                    row.get::<_, String>("kind")?,
                    row.get::<_, Option<String>>("qualified_name")?,
                    row.get::<_, String>("file_path")?,
                    row.get::<_, String>("repo")?,
                    row.get::<_, Option<String>>("chunk")?.unwrap_or_default(),
                ))
            })
            .into_iter()
            .flat_map(|rows| rows.filter_map(|r| r.ok()));
        for (symbol_id, name, kind, qualified_name, file_path, repo, chunk_text) in rows {
            metadata.insert(
                symbol_id,
                (name, kind, qualified_name, file_path, repo, chunk_text),
            );
        }
    }
    ids.iter()
        .filter_map(|(id, score)| {
            let (name, kind, qualified_name, file_path, repo, chunk) = metadata.get(id)?;
            Some(SemanticMatch {
                id: id.clone(),
                kind: kind.clone(),
                name: name.clone(),
                qualified_name: qualified_name.clone(),
                file_path: file_path.clone(),
                repo: repo.clone(),
                score: round4(*score),
                provenance: "semantic".to_string(),
                reranked: false,
                chunk: chunk.clone(),
            })
        })
        .collect()
}

/// Provenance label for a semantic-only hit; shared with the memory tools.
pub fn semantic_provenance(env: &SemanticEnv) -> String {
    if env.hash_fallback {
        "semantic (hash backend)".to_string()
    } else {
        "semantic".to_string()
    }
}

fn fused_provenance(env: &SemanticEnv) -> String {
    if env.hash_fallback {
        "fused(bm25+semantic, hash)".to_string()
    } else {
        "fused(bm25+semantic)".to_string()
    }
}

/// Dense retrieval: ANN when enabled and non-empty for the model, else brute cosine scan.
fn dense_retrieve(
    conn: &Connection,
    env: &SemanticEnv,
    embedded: Result<(Vec<u8>, usize), String>,
    threshold: f64,
    pool_size: usize,
) -> Vec<SemanticMatch> {
    LAST_DENSE_ERROR.with(|cell| *cell.borrow_mut() = embedded.as_ref().err().cloned());
    let Ok((q_blob, q_dim)) = embedded else {
        return Vec::new();
    };
    if env.ann_enabled
        && let Ok(Some(hits)) = cairn_store::vec0::ann_query(
            conn,
            &env.model,
            &q_blob,
            pool_size as i64,
            cairn_store::vec0::VecSource::Embeddings,
        )
        && !hits.is_empty()
    {
        return candidates_from_ann_hits(conn, &env.model, &hits, threshold);
    }
    let rows = brute_rows(conn, &env.model, 50_000);
    if rows.is_empty() {
        return Vec::new();
    }
    let vectors: Vec<(Vec<u8>, i64)> = rows.iter().map(|row| (row.vec.clone(), row.dim)).collect();
    let (scored, dim_mismatches) = cosine_scan_with_mismatches(&q_blob, q_dim, &vectors, threshold);
    if dim_mismatches > 0 {
        LAST_DIM_MISMATCH.with(|c| c.set(dim_mismatches));
    }
    scored
        .into_iter()
        .take(pool_size)
        .filter_map(|(score, index)| {
            let row = rows.get(index)?;
            Some(SemanticMatch {
                id: row.symbol_id.clone(),
                kind: row.kind.clone(),
                name: row.name.clone(),
                qualified_name: row.qualified_name.clone(),
                file_path: row.file_path.clone(),
                repo: row.repo.clone(),
                score: round4(score),
                provenance: semantic_provenance(env),
                reranked: false,
                chunk: row.chunk.clone(),
            })
        })
        .collect()
}

/// Normalized top-to-edge margin of a fused (RRF) ranking, in [0, 1].
fn fused_margin(candidates: &[SemanticMatch], limit: usize) -> f64 {
    if candidates.len() <= 1 {
        return 1.0;
    }
    let top = candidates[0].score;
    if top <= 0.0 {
        return 0.0;
    }
    let edge = candidates[(limit - 1).min(candidates.len() - 1)].score;
    (top - edge) / top
}

/// Whether the query is an exact (case-insensitive) reference to the top hit.
fn exact_name_hit(query: &str, top: &SemanticMatch) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return false;
    }
    let name = top.name.trim().to_lowercase();
    let qual = top
        .qualified_name
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_lowercase();
    q == name || q == qual || qual.ends_with(&format!(".{q}"))
}

/// Whether the fused ranking is decisive enough to skip the rerank stage.
fn fused_confident(
    query: &str,
    candidates: &[SemanticMatch],
    limit: usize,
    env: &SemanticEnv,
) -> bool {
    fused_margin(candidates, limit) >= env.min_margin
        && candidates
            .first()
            .map(|top| exact_name_hit(query, top))
            .unwrap_or(false)
}

fn vectors_carry_token_overlap_only(env: &SemanticEnv) -> bool {
    env.hash_fallback || backend_name() == "hash"
}

/// Reject rerank skipping for sparse, degraded, or hash-backed rankings.
fn confidence_gate(
    query: &str,
    candidates: &[SemanticMatch],
    limit: usize,
    env: &SemanticEnv,
) -> bool {
    !vectors_carry_token_overlap_only(env)
        && !candidates.is_empty()
        && fused_confident(query, candidates, limit, env)
}

/// Return top-k symbols by cosine similarity to a natural-language query.
pub fn semantic_search(
    conn: &Connection,
    query: &str,
    limit: usize,
    threshold: f64,
    env: &SemanticEnv,
) -> Vec<SemanticMatch> {
    let embedded = embed_query(env, query);
    semantic_search_with_vec(conn, query, limit, threshold, env, embedded)
}

/// `semantic_search` reusing an already-embedded query vector.
pub(crate) fn semantic_search_with_vec(
    conn: &Connection,
    query: &str,
    limit: usize,
    threshold: f64,
    env: &SemanticEnv,
    embedded: Result<(Vec<u8>, usize), String>,
) -> Vec<SemanticMatch> {
    let pool_size = if env.rerank_on {
        (limit * 5).max(50)
    } else {
        limit
    };
    let mut candidates = dense_retrieve(conn, env, embedded, threshold, pool_size);
    let mut fusion_used = false;

    if env.fusion_enabled
        && let Ok(sparse) = search_symbols(conn, query, None, 30)
    {
        let bm25_map: HashMap<String, &SymbolRow> =
            sparse.iter().map(|r| (r.id.clone(), r)).collect();
        let bm25_ids: Vec<String> = sparse.iter().map(|r| r.id.clone()).collect();
        let dense_map: HashMap<String, SemanticMatch> = candidates
            .iter()
            .map(|c| (c.id.clone(), c.clone()))
            .collect();
        let dense_ids: Vec<String> = candidates.iter().map(|c| c.id.clone()).collect();
        let mut fused: Vec<SemanticMatch> = Vec::with_capacity(bm25_map.len() + dense_map.len());
        for (doc_id, fused_score) in rrf_fuse(&[bm25_ids, dense_ids], 60) {
            let in_bm25 = bm25_map.contains_key(&doc_id);
            let mut base = match dense_map.get(&doc_id) {
                Some(dense) => {
                    let mut base = dense.clone();
                    base.provenance = if in_bm25 {
                        fused_provenance(env)
                    } else {
                        semantic_provenance(env)
                    };
                    base
                }
                None => {
                    let row = bm25_map[&doc_id];
                    SemanticMatch {
                        id: doc_id.clone(),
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
            };
            base.score = round4(fused_score);
            fused.push(base);
        }
        candidates = fused;
        fusion_used = true;
    }

    // Confidence gate: skip rerank only with a decisive margin and an exact
    // raw-query name hit; never when hash vectors carry the ranking.
    let rerank_on = env.rerank_on
        && !(env.rerank_override.is_none()
            && fusion_used
            && confidence_gate(query, &candidates, limit, env));
    if rerank_on {
        let passages: Vec<String> = candidates.iter().map(rerank_passage).collect();
        if let Some(scores) = cairn_embed::rerank_native::rerank_scores(query, &passages) {
            candidates = apply_rerank_scores(candidates, &scores, env.min_margin);
        }
    }
    candidates.truncate(limit);
    candidates
}

/// The passage a cross-encoder scores: the qualified identity plus the chunk head.
fn rerank_passage(m: &SemanticMatch) -> String {
    let identity = m.qualified_name.as_deref().unwrap_or(&m.name);
    if m.chunk.is_empty() {
        format!("{identity} ({}) [{}]", m.file_path, m.repo)
    } else {
        let head: String = m.chunk.chars().take(1000).collect();
        format!("{identity}\n{head}")
    }
}

/// Reorder by cross-encoder score (desc), prune the tail below
/// `best - margin`, and mark the survivors; a length mismatch degrades to
/// the incoming order.
fn apply_rerank_scores(
    candidates: Vec<SemanticMatch>,
    scores: &[f64],
    margin: f64,
) -> Vec<SemanticMatch> {
    if scores.len() != candidates.len() || candidates.is_empty() {
        return candidates;
    }
    let mut order: Vec<usize> = (0..candidates.len()).collect();
    order.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]));
    let best = scores[order[0]];
    order
        .into_iter()
        .filter(|&i| best - scores[i] <= margin)
        .map(|i| {
            let mut m = candidates[i].clone();
            m.score = scores[i];
            m.provenance = "rerank".to_string();
            m.reranked = true;
            m
        })
        .collect()
}

/// Render the semantic-search prose response.
pub fn render_semantic_search(query: &str, rows: &[SemanticMatch], fusion_on: bool) -> String {
    if rows.is_empty() {
        let threshold_note = if fusion_on {
            ""
        } else {
            " above the cosine threshold"
        };
        return format!(
            "No matches for '{query}' -- neither the vector scan nor the \
             BM25 fallback found anything{threshold_note}. \
             The corpus may not be embedded yet (run `cairn embed` to index), or the \
             wording may not match any token. Try search_symbols(\"...\") for a \
             lexical match, or rephrase with more specific terms.{}",
            dense_error_note()
        );
    }
    let mut out = format!(
        "=== semantic_search: \"{query}\" ({} match(es)) ===",
        rows.len()
    );
    for r in rows {
        let short = r.file_path.rsplit('/').next().unwrap_or("");
        let label = if r.reranked {
            format!("rerank {:.2}", r.score)
        } else {
            format!("{} {:.2}", r.provenance, r.score)
        };
        out.push_str(&format!(
            "\n  [{label}] {} {}  ({short})  [{}]",
            r.kind,
            r.qualified_name.as_deref().unwrap_or(&r.name),
            r.repo
        ));
        if !r.chunk.is_empty()
            && let Some(first_line) = r.chunk.split('\n').next()
            && !first_line.is_empty()
        {
            out.push_str(&format!("\n    {first_line}"));
        }
    }
    out.push_str("\n\n");
    out.push_str(
        "Note: these are similarity-scored fuzzy matches, not structural edges. \
         Use get_callers/impact_analysis to verify precise relationships.",
    );
    out.push_str(&dense_error_note());
    out
}

/// Trailing line naming why the vector scan was skipped, or empty when it ran.
fn dense_error_note() -> String {
    take_dense_error().map_or_else(String::new, |reason| {
        format!("\n  Vector scan skipped: {reason}")
    })
}

/// Tool-boundary `semantic_search`: gates, runs the pipeline, renders.
pub fn semantic_search_response(
    conn: &Connection,
    query: &str,
    limit: usize,
    rerank: Option<bool>,
) -> String {
    let limit = limit.clamp(1, 1000);
    let env = semantic_env(rerank);
    if env.backend == EffectiveBackend::Unavailable {
        return install_hint();
    }
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) AS c FROM embeddings WHERE model = ?",
            [&env.model],
            |row| row.get("c"),
        )
        .unwrap_or(0);
    if count == 0 {
        return empty_index_hint();
    }
    let matches = semantic_search(conn, query, limit, 0.3, &env);
    render_semantic_search(query, &matches, env.fusion_enabled)
}

#[cfg(test)]
mod tests;
