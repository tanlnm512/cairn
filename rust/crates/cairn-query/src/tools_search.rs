//! Symbol name search (`keyword_symbols`) and the ranking primitives of the knowledge side.

use std::collections::{HashMap, HashSet};

use rusqlite::Connection;

pub use cairn_embed::*;

// --- lexical: FTS5 bm25 with the LIKE fallback ------------------------------

/// One `keyword_symbols` result row.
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
pub fn keyword_symbols(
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

// --- cosine scan + RRF -------------------------------------------------------

/// Rank `(vec, dim)` rows by cosine to `q_blob`; returns `(score, row index)`
/// descending and stable, skipping dim-mismatched, malformed, zero-norm rows.
pub fn cosine_scan(
    q_blob: &[u8],
    q_dim: usize,
    rows: &[(Vec<u8>, i64)],
    threshold: f64,
) -> Vec<(f64, usize)> {
    let q = decode_f32s(q_blob);
    let q_norm = l2_norm(&q);
    if q_norm == 0.0 {
        return Vec::new();
    }
    let q_unit: Vec<f64> = q
        .iter()
        .map(|x| f64::from(*x) / f64::from(q_norm))
        .collect();
    let blob_size = q_dim * 4;
    let mut scored: Vec<(f64, usize)> = Vec::new();
    for (index, (vec_blob, dim)) in rows.iter().enumerate() {
        if *dim != q_dim as i64 || vec_blob.len() != blob_size {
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
    scored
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

/// Provenance label for a semantic-only hit; shared with the memory tools.
pub fn semantic_provenance(env: &SemanticEnv) -> String {
    if env.hash_fallback {
        "semantic (hash backend)".to_string()
    } else {
        "semantic".to_string()
    }
}

#[cfg(test)]
mod tests;
