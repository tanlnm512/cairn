//! Embeddings build path: chunking, stale re-embedding, multivector, orphan
//! reap, and term-df refresh for the hash and embeddings-server backends.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::env;

use rusqlite::Connection;
use sha2::{Digest, Sha256};

use crate::scanner;
use crate::timefmt::now_iso;
use cairn_embed::{
    DEFAULT_DIM, EffectiveBackend, NATIVE_MODEL, floats_to_blob, hash_vec, install_hint,
    native_embed_texts, semantic_env, server_base_url, server_embed, server_model,
};
use cairn_store::vec0;

/// Chunk token budget approximated at 4 chars per token.
pub const DEFAULT_MAX_TOKENS: usize = 512;

// --- backend resolution -------------------------------------------------------

enum Transport {
    Hash,
    Server {
        base: String,
        model: String,
        api_key: Option<String>,
    },
    Native,
}

struct EmbedEnv {
    transport: Transport,
    /// Row stamp scoping staleness and vec0 tables (`current_model()`).
    model: String,
}

/// Resolve the effective backend once: transport, availability, and stamp.
fn resolve_embed_env() -> Result<EmbedEnv, String> {
    let name = cairn_embed::backend_name();
    let known = ["local", "hash", "native", "server", "omlx", "ollama"];
    if !known.contains(&name.as_str()) {
        return Err(format!(
            "unknown CAIRN_EMBED_BACKEND '{name}': expected one of {}",
            known.join(", ")
        ));
    }
    let env = semantic_env(None);
    match env.backend {
        EffectiveBackend::Hash => Ok(EmbedEnv {
            transport: Transport::Hash,
            model: env.model,
        }),
        EffectiveBackend::Server => Ok(EmbedEnv {
            transport: Transport::Server {
                base: env
                    .server_base_url
                    .clone()
                    .ok_or_else(|| "server backend resolved without a base URL".to_string())?,
                model: server_model(),
                api_key: env.server_api_key.clone(),
            },
            model: env.model,
        }),
        EffectiveBackend::Native => Ok(EmbedEnv {
            transport: Transport::Native,
            model: NATIVE_MODEL.to_string(),
        }),
        EffectiveBackend::Unavailable => {
            let name = cairn_embed::backend_name();
            if name == "native" {
                Err(format!(
                    "embedding backend 'native' unavailable; {}",
                    cairn_embed::native_feature_hint()
                ))
            } else if name == "server" {
                let base = server_base_url(&name).unwrap_or_default();
                Err(format!(
                    "embedding server unavailable: GET {base}/models must return 200 and \
                     list model '{}'; or set CAIRN_EMBED_BACKEND=hash for a dep-free fallback",
                    server_model()
                ))
            } else {
                Err(format!(
                    "embedding backend '{name}' unavailable; {}",
                    install_hint()
                ))
            }
        }
    }
}

/// Embed texts through the effective backend; returns `(blobs, dim)`.
fn embed_texts(env: &EmbedEnv, texts: &[String]) -> Result<(Vec<Vec<u8>>, usize), String> {
    match &env.transport {
        Transport::Hash => {
            let blobs = texts
                .iter()
                .map(|t| {
                    let vec = hash_vec(t);
                    let floats: Vec<f32> = vec.iter().map(|&v| v as f32).collect();
                    floats_to_blob(&floats)
                })
                .collect();
            Ok((blobs, DEFAULT_DIM))
        }
        Transport::Server {
            base,
            model,
            api_key,
        } => server_embed(texts, base, model, api_key.as_deref()),
        Transport::Native => native_embed_texts(texts, texts.len()),
    }
}

// --- chunking -----------------------------------------------------------------

/// One symbol row with the chunk inputs selected from `symbols`/`files`.
pub struct EmbedRow {
    pub id: String,
    pub name: String,
    pub qualified_name: Option<String>,
    pub kind: String,
    pub docstring: Option<String>,
    pub line_start: Option<i64>,
    pub parameters: Option<String>,
    pub return_type: Option<String>,
    pub parent_scope: Option<String>,
    pub imports_summary: Option<String>,
    pub body: Option<String>,
    pub file_path: Option<String>,
    pub repo: Option<String>,
    pub existing_hash: Option<String>,
}

fn truthy(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|s| !s.is_empty())
}

/// One symbol's chunk using the selected ablation variant (default `B`).
pub fn chunk_for_symbol(
    row: &EmbedRow,
    signature: Option<&str>,
    variant: Option<&str>,
    max_tokens: usize,
) -> String {
    let v = variant
        .map(str::to_string)
        .or_else(|| env::var("CAIRN_CHUNK_VARIANT").ok())
        .unwrap_or_else(|| "B".to_string())
        .to_uppercase();
    let kind = row.kind.trim();
    let qname = match truthy(&row.qualified_name) {
        Some(q) => q.trim(),
        None => row.name.trim(),
    };
    let doc = row.docstring.as_deref().map(str::trim).unwrap_or("");
    let sig = signature.unwrap_or("").trim();

    let drop_scope_extras = v == "B_NO_SCOPE" || v == "B_IDENTITIES";

    let mut scope_header: Vec<String> = Vec::new();
    if let Some(file_path) = truthy(&row.file_path) {
        scope_header.push(format!("File: {file_path}"));
    }
    if let Some(parent_scope) = truthy(&row.parent_scope).filter(|_| !drop_scope_extras) {
        scope_header.push(format!("Enclosing Scope: {parent_scope}"));
    }
    if let Some(imports_summary) = truthy(&row.imports_summary).filter(|_| !drop_scope_extras) {
        scope_header.push(format!("Imports: {imports_summary}"));
    }

    let mut parts: Vec<String> = Vec::new();
    if !scope_header.is_empty() {
        parts.push(scope_header.join("\n"));
    }

    let header = format!("{kind} {qname}").trim().to_string();
    if !header.is_empty() {
        parts.push(header.clone());
    }

    if v == "A" {
        let first_line = sig.split('\n').next().unwrap_or("");
        if !first_line.is_empty() && first_line != header {
            parts.push(first_line.to_string());
        }
        if !doc.is_empty() {
            parts.push(doc.to_string());
        }
    } else if matches!(
        v.as_str(),
        "B" | "C" | "B_NO_SCOPE" | "B_NO_SIG" | "B_IDENTITIES" | "C_TRIM"
    ) {
        if !sig.is_empty() && sig != header {
            parts.push(format!("Signature: {sig}"));
        }
        let keep_sig = v != "B_NO_SIG" && v != "B_IDENTITIES";
        if let Some(params_raw) = truthy(&row.parameters).filter(|_| keep_sig) {
            parts.push(format!("Parameters: {params_raw}"));
        }
        if let Some(ret_type) = truthy(&row.return_type).filter(|_| keep_sig) {
            parts.push(format!("Return Type: {ret_type}"));
        }
        if !doc.is_empty() {
            parts.push(format!("Docstring: {doc}"));
        }
        if (v == "C" || v == "C_TRIM")
            && let Some(body) = truthy(&row.body)
        {
            let body = if v == "C_TRIM" {
                let cap = max_tokens * 4 / 2;
                body.chars().take(cap).collect::<String>()
            } else {
                body.to_string()
            };
            parts.push(format!("Body:\n{body}"));
        }
    }

    let res = if parts.is_empty() {
        if !qname.is_empty() {
            qname.to_string()
        } else {
            kind.to_string()
        }
    } else {
        parts.join("\n")
    };
    cap_chars(res, max_tokens * 4)
}

/// `text` cut to its first `max_chars` characters.
fn cap_chars(text: String, max_chars: usize) -> String {
    if text.chars().count() > max_chars {
        text.chars().take(max_chars).collect()
    } else {
        text
    }
}

/// The name-only multi-vector text for a symbol, capped like the base text.
pub fn name_text_for_symbol(row: &EmbedRow, signature: Option<&str>) -> String {
    let kind = row.kind.trim();
    let qname = match truthy(&row.qualified_name) {
        Some(q) => q.trim(),
        None => row.name.trim(),
    };
    let sig = signature.unwrap_or("").trim();
    let header = format!("{kind} {qname}").trim().to_string();
    let mut parts: Vec<String> = Vec::new();
    if !header.is_empty() {
        parts.push(header.clone());
    }
    let first_line = sig.split('\n').next().unwrap_or("");
    if !first_line.is_empty() && first_line != header {
        parts.push(first_line.to_string());
    }
    cap_chars(parts.join("\n"), DEFAULT_MAX_TOKENS * 4)
}

/// The symbol's stripped docstring, or an empty string.
pub fn docstring_text_for_symbol(row: &EmbedRow) -> String {
    row.docstring
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .to_string()
}

/// One multi-vector text for a symbol and kind; `Err` on an unknown kind.
pub fn mv_text_for_kind(
    row: &EmbedRow,
    vector_kind: &str,
    signature: Option<&str>,
) -> Result<String, String> {
    match vector_kind {
        "name" => Ok(name_text_for_symbol(row, signature)),
        "docstring" => Ok(docstring_text_for_symbol(row)),
        other => Err(format!("unknown vector_kind: {other:?}")),
    }
}

fn chunk_hash(chunk: &str) -> String {
    scanner::hex(&Sha256::digest(chunk.as_bytes()))
}

/// Declaration lines keyed by symbol id, omitting unreadable symbols; the
/// count reports rows whose located source line could not be read.
fn signature_lines_for_rows(
    workspace: &str,
    rows: &[EmbedRow],
) -> (HashMap<String, String>, usize) {
    let mut by_file: BTreeMap<(String, String), Vec<(String, i64)>> = BTreeMap::new();
    for r in rows {
        let (Some(path), Some(repo)) = (truthy(&r.file_path), truthy(&r.repo)) else {
            continue;
        };
        let Some(ls) = r.line_start else { continue };
        if ls < 1 {
            continue;
        }
        by_file
            .entry((repo.to_string(), path.to_string()))
            .or_default()
            .push((r.id.clone(), ls));
    }

    let mut out = HashMap::new();
    let mut unreadable = 0usize;
    for ((repo, path), entries) in by_file {
        let abs = scanner::resolve_file_path(workspace, &repo, &path);
        // errors="replace" parity: undecodable bytes become U+FFFD, not a skip.
        let bytes = match std::fs::read(&abs) {
            Ok(bytes) => bytes,
            Err(_) => {
                unreadable += entries.len();
                continue;
            }
        };
        let content = String::from_utf8_lossy(&bytes);
        let lines: Vec<&str> = content.lines().collect();
        for (sid, ls) in entries {
            let idx = (ls - 1) as usize;
            if idx < lines.len() {
                out.insert(sid, lines[idx].trim().to_string());
            } else {
                unreadable += 1;
            }
        }
    }
    (out, unreadable)
}

// --- stale selection ------------------------------------------------------------

struct StaleRow {
    id: String,
    chunk: String,
    hash: String,
}

/// Rows, stale chunks, declaration lines, and unreadable-signature count.
type Selection = (Vec<EmbedRow>, Vec<StaleRow>, HashMap<String, String>, usize);

const SELECT_EMBED_ROWS: &str = "SELECT s.id, s.name, s.qualified_name, s.kind, s.docstring,
                s.line_start, s.parameters, s.return_type,
                s.parent_scope, s.imports_summary, s.body,
                f.path AS file_path, f.repo_id AS repo,
                e.content_hash AS existing_hash
         FROM symbols s
         JOIN files f ON s.file_id = f.id
         LEFT JOIN embeddings e ON e.symbol_id = s.id AND e.model = ?1";

fn embed_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<EmbedRow> {
    Ok(EmbedRow {
        id: r.get(0)?,
        name: r.get(1)?,
        qualified_name: r.get(2)?,
        kind: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
        docstring: r.get(4)?,
        line_start: r.get(5)?,
        parameters: r.get(6)?,
        return_type: r.get(7)?,
        parent_scope: r.get(8)?,
        imports_summary: r.get(9)?,
        body: r.get(10)?,
        file_path: r.get(11)?,
        repo: r.get(12)?,
        existing_hash: r.get(13)?,
    })
}

/// Symbol rows for `symbol_ids` (every symbol when None), ordered by id;
/// an id list is bound one `SQLITE_IN_CHUNK` slice per statement.
fn select_embed_rows(
    conn: &Connection,
    model: &str,
    symbol_ids: Option<&[String]>,
) -> rusqlite::Result<Vec<EmbedRow>> {
    let collect = |where_clause: &str,
                   params: Vec<&dyn rusqlite::ToSql>|
     -> rusqlite::Result<Vec<EmbedRow>> {
        let sql = format!("{SELECT_EMBED_ROWS} {where_clause} ORDER BY s.id");
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params.as_slice(), embed_row)?;
        rows.collect()
    };
    let Some(ids) = symbol_ids else {
        return collect("WHERE s.kind IS NOT NULL", vec![&model]);
    };
    let mut all: Vec<EmbedRow> = Vec::new();
    for chunk in ids.chunks(cairn_store::conn::SQLITE_IN_CHUNK) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let mut params: Vec<&dyn rusqlite::ToSql> = vec![&model];
        params.extend(chunk.iter().map(|id| id as &dyn rusqlite::ToSql));
        all.extend(collect(
            &format!("WHERE s.kind IS NOT NULL AND s.id IN ({placeholders})"),
            params,
        )?);
    }
    all.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(all)
}

fn select_stale_symbols(
    conn: &Connection,
    model: &str,
    symbol_ids: Option<&[String]>,
    workspace: &str,
) -> rusqlite::Result<Selection> {
    let owned_ids: Vec<String> = match symbol_ids {
        None => Vec::new(),
        Some(ids) => ids.iter().filter(|s| !s.is_empty()).cloned().collect(),
    };
    if symbol_ids.is_some() && owned_ids.is_empty() {
        return Ok((Vec::new(), Vec::new(), HashMap::new(), 0));
    }
    let all = select_embed_rows(conn, model, symbol_ids.map(|_| &owned_ids[..]))?;

    let (signatures, failed_signature_reads) = signature_lines_for_rows(workspace, &all);
    let mut stale: Vec<StaleRow> = Vec::new();
    for r in &all {
        let chunk = chunk_for_symbol(
            r,
            signatures.get(&r.id).map(String::as_str),
            None,
            DEFAULT_MAX_TOKENS,
        );
        if chunk.trim().is_empty() {
            continue;
        }
        let hash = chunk_hash(&chunk);
        if r.existing_hash.as_deref() != Some(hash.as_str()) {
            stale.push(StaleRow {
                id: r.id.clone(),
                chunk,
                hash,
            });
        }
    }
    Ok((all, stale, signatures, failed_signature_reads))
}

// --- corpus embedding ------------------------------------------------------------

/// Upsert one base row for a symbol that still exists at write time; a symbol
/// removed by a concurrent reindex inserts nothing.
const UPSERT_EMBEDDING: &str = "INSERT INTO embeddings
     (symbol_id, model, dim, vec, chunk, content_hash, embedded_at)
     SELECT s.id, ?2, ?3, ?4, ?5, ?6, ?7 FROM symbols s WHERE s.id = ?1
     ON CONFLICT(symbol_id, model) DO UPDATE SET
     dim=excluded.dim, vec=excluded.vec, chunk=excluded.chunk,
     content_hash=excluded.content_hash, embedded_at=excluded.embedded_at";

/// Upsert one multi-vector row for a symbol that still exists at write time.
const UPSERT_EMBEDDING_MV: &str = "INSERT INTO embeddings_mv
     (symbol_id, model, vector_kind, dim, vec, chunk, content_hash, embedded_at)
     SELECT s.id, ?2, ?3, ?4, ?5, ?6, ?7, ?8 FROM symbols s WHERE s.id = ?1
     ON CONFLICT(symbol_id, model, vector_kind) DO UPDATE SET
     dim=excluded.dim, vec=excluded.vec, chunk=excluded.chunk,
     content_hash=excluded.content_hash, embedded_at=excluded.embedded_at";

/// Counts reported by one embed pass (`embed_all`/`embed_symbols` summaries).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbedSummary {
    pub model: String,
    pub embedded: usize,
    pub attempted: usize,
    pub failed_batches: usize,
    /// Stale rows not embedded because --limit cut them.
    pub limit_cut: usize,
    pub skipped: usize,
    pub total: usize,
    pub reaped: usize,
    pub mv_embedded: Option<usize>,
    /// Rows whose vec0 entry was synced in place (`embed_symbols` only).
    pub ann_synced: usize,
    /// Located source lines that could not be read during the pass.
    pub failed_signature_reads: usize,
}

/// Embed stale symbols and refresh orphan, multivector, and term-df state;
/// every write re-takes the build lock via `pin`, so the caller must not hold it.
/// A failed batch is counted and skipped; committed batches stay.
pub fn embed_all(
    conn: &Connection,
    workspace: &str,
    batch_size: usize,
    limit: Option<usize>,
    reap_orphans: bool,
    multivector: bool,
    pin: &cairn_store::swap::StorePin,
) -> Result<EmbedSummary, String> {
    if batch_size == 0 {
        return Err("batch_size must be >= 1".to_string());
    }
    let env = resolve_embed_env()?;

    let reaped = if reap_orphans {
        let _guard = pin.write_lock()?;
        reap_orphaned_embeddings(conn).map_err(|e| e.to_string())?
    } else {
        0
    };

    let (all_rows, stale_rows, signatures, failed_signature_reads) =
        select_stale_symbols(conn, &env.model, None, workspace).map_err(|e| e.to_string())?;

    let stale_total = stale_rows.len();
    let mut stale_rows = stale_rows;
    let mut limit_cut = 0usize;
    if let Some(limit) = limit
        && stale_rows.len() > limit
    {
        limit_cut = stale_rows.len() - limit;
        stale_rows.truncate(limit);
    }

    let total = stale_rows.len();
    let now = now_iso();
    let mut embedded = 0usize;
    let mut failed_batches = 0usize;
    for batch in stale_rows.chunks(batch_size) {
        let texts: Vec<String> = batch.iter().map(|s| s.chunk.clone()).collect();
        let (blobs, _dim) = match embed_texts(&env, &texts) {
            Ok(ok) => ok,
            // A failed batch is counted and skipped; committed batches stay.
            Err(_) => {
                failed_batches += 1;
                continue;
            }
        };
        let _guard = pin.write_lock()?;
        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        for (stale, blob) in batch.iter().zip(&blobs) {
            let dim = (blob.len() / 4) as i64;
            embedded += tx
                .execute(
                    UPSERT_EMBEDDING,
                    rusqlite::params![stale.id, env.model, dim, blob, stale.chunk, stale.hash, now],
                )
                .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
    }

    let (mv_embedded, mv_failed) = if multivector {
        embed_mv_kinds(conn, &env, &all_rows, &signatures, batch_size, limit, pin)
    } else {
        (0, 0)
    };
    failed_batches += mv_failed;

    if embedded > 0 || reaped > 0 || mv_embedded > 0 {
        let _guard = pin.write_lock()?;
        rebuild_term_df(conn).map_err(|e| e.to_string())?;
    }

    Ok(EmbedSummary {
        model: env.model,
        embedded,
        attempted: total,
        failed_batches,
        limit_cut,
        skipped: all_rows.len() - stale_total,
        total: all_rows.len(),
        reaped,
        mv_embedded: multivector.then_some(mv_embedded),
        ann_synced: 0,
        failed_signature_reads,
    })
}

/// The stamp the configured backend names, probed or not; None for an
/// unrecognized backend name.
fn intended_model() -> Option<String> {
    let name = cairn_embed::backend_name();
    match name.as_str() {
        "local" | "hash" => Some(cairn_embed::HASH_MODEL.to_string()),
        "native" => Some(NATIVE_MODEL.to_string()),
        "server" | "omlx" | "ollama" => cairn_embed::server_model_stamp(&name).ok(),
        _ => None,
    }
}

/// The embed debt of a reindex, with no backend contact: reindexed symbols
/// left without a row under the stamp the configured backend names (or, for
/// an unrecognized backend, under the stamps the reindex dropped).
pub fn embed_debt(conn: &Connection, symbol_ids: &[String], dropped_models: &[String]) -> usize {
    owed_embeddings(conn, symbol_ids, dropped_models, intended_model())
}

/// Re-embed reindexed symbols under a real backend; else return the debt
/// count: reindexed symbols left without a row for the current model. A
/// backend that cannot resolve re-embeds nothing and still owes the count.
pub fn reembed_updated_symbols(
    conn: &Connection,
    workspace: &str,
    symbol_ids: &[String],
    dropped_models: &[String],
) -> usize {
    if symbol_ids.is_empty() {
        return 0;
    }
    let env = resolve_embed_env();
    if let Ok(env) = &env
        && !matches!(env.transport, Transport::Hash)
        && embed_symbols(conn, workspace, symbol_ids, true).is_ok()
    {
        return 0;
    }
    owed_embeddings(
        conn,
        symbol_ids,
        dropped_models,
        env.as_ref()
            .ok()
            .map(|e| e.model.clone())
            .or_else(intended_model),
    )
}

/// Reindexed symbols with no row under the named stamp, or under the dropped
/// stamps when no backend names one. Nothing is owed unless the reindex
/// dropped rows or the store already carries the stamp.
fn owed_embeddings(
    conn: &Connection,
    symbol_ids: &[String],
    dropped_models: &[String],
    named: Option<String>,
) -> usize {
    if symbol_ids.is_empty() {
        return 0;
    }
    let stamps: Vec<String> = named
        .map(|model| vec![model])
        .unwrap_or_else(|| dropped_models.to_vec());
    if stamps.is_empty() {
        return 0;
    }
    let owed = !dropped_models.is_empty()
        || conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM embeddings WHERE model = ?)",
                [&stamps[0]],
                |r| r.get::<_, bool>(0),
            )
            .unwrap_or(false);
    if !owed {
        return 0;
    }
    missing_embeddings(conn, symbol_ids, &stamps)
}

/// Reindexed symbols with no row under any of `stamps`; an unreadable count
/// owes every symbol rather than none.
fn missing_embeddings(conn: &Connection, symbol_ids: &[String], stamps: &[String]) -> usize {
    let mut missing = 0usize;
    for chunk in symbol_ids.chunks(cairn_store::conn::SQLITE_IN_CHUNK) {
        let placeholders = vec!["?"; chunk.len()].join(", ");
        let stamp_params = vec!["?"; stamps.len()].join(", ");
        let sql = format!(
            "SELECT COUNT(*) FROM symbols s WHERE s.id IN ({placeholders}) \
             AND NOT EXISTS (SELECT 1 FROM embeddings e \
                             WHERE e.symbol_id = s.id AND e.model IN ({stamp_params}))"
        );
        let params: Vec<&str> = chunk.iter().chain(stamps).map(String::as_str).collect();
        match conn.query_row(&sql, rusqlite::params_from_iter(params), |r| {
            r.get::<_, i64>(0)
        }) {
            Ok(n) => missing += n as usize,
            Err(_) => return symbol_ids.len(),
        }
    }
    missing
}

/// Embed selected symbols and synchronously sync their vec0 rows.
pub fn embed_symbols(
    conn: &Connection,
    workspace: &str,
    symbol_ids: &[String],
    sync_ann: bool,
) -> Result<EmbedSummary, String> {
    let env = resolve_embed_env()?;
    let ids: Vec<String> = symbol_ids
        .iter()
        .filter(|s| !s.is_empty())
        .cloned()
        .collect();
    if ids.is_empty() {
        return Ok(EmbedSummary {
            model: env.model,
            embedded: 0,
            attempted: 0,
            failed_batches: 0,
            limit_cut: 0,
            skipped: 0,
            total: 0,
            reaped: 0,
            mv_embedded: None,
            ann_synced: 0,
            failed_signature_reads: 0,
        });
    }

    let (rows, stale_rows, _signatures, failed_signature_reads) =
        select_stale_symbols(conn, &env.model, Some(&ids), workspace).map_err(|e| e.to_string())?;
    if stale_rows.is_empty() {
        return Ok(EmbedSummary {
            model: env.model,
            embedded: 0,
            attempted: 0,
            failed_batches: 0,
            limit_cut: 0,
            skipped: rows.len(),
            total: rows.len(),
            reaped: 0,
            mv_embedded: None,
            ann_synced: 0,
            failed_signature_reads,
        });
    }

    let texts: Vec<String> = stale_rows.iter().map(|s| s.chunk.clone()).collect();
    let (blobs, _dim) = embed_texts(&env, &texts)?;
    let now = now_iso();

    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let mut ann_synced = 0usize;
    for (stale, blob) in stale_rows.iter().zip(&blobs) {
        let dim = (blob.len() / 4) as i64;
        tx.execute(
            UPSERT_EMBEDDING,
            rusqlite::params![stale.id, env.model, dim, blob, stale.chunk, stale.hash, now],
        )
        .map_err(|e| e.to_string())?;
        if sync_ann {
            let rowid: Option<i64> = tx
                .query_row(
                    "SELECT rowid FROM embeddings WHERE symbol_id = ?1 AND model = ?2",
                    rusqlite::params![stale.id, env.model],
                    |r| r.get(0),
                )
                .map(Some)
                .or_else(|e| match e {
                    rusqlite::Error::QueryReturnedNoRows => Ok(None),
                    other => Err(other),
                })
                .map_err(|e| e.to_string())?;
            if let Some(rowid) = rowid
                && cairn_embed::ann_backend_enabled()
                && vec0::sync_index_row(conn, &env.model, rowid, blob).unwrap_or(false)
            {
                ann_synced += 1;
            }
        }
    }
    tx.commit().map_err(|e| e.to_string())?;

    Ok(EmbedSummary {
        model: env.model,
        embedded: stale_rows.len(),
        attempted: stale_rows.len(),
        failed_batches: 0,
        limit_cut: 0,
        skipped: rows.len() - stale_rows.len(),
        total: rows.len(),
        reaped: 0,
        mv_embedded: None,
        ann_synced,
        failed_signature_reads,
    })
}

/// Refresh stale multi-vector rows and delete vanished docstring rows; every
/// write re-takes the build lock via `pin`. Returns `(embedded, failed
/// batches)`; a failed batch is counted and skipped, never propagated.
fn embed_mv_kinds(
    conn: &Connection,
    env: &EmbedEnv,
    rows: &[EmbedRow],
    signatures: &HashMap<String, String>,
    batch_size: usize,
    limit: Option<usize>,
    pin: &cairn_store::swap::StorePin,
) -> (usize, usize) {
    let mut existing: HashMap<(String, String), String> = HashMap::new();
    let mut loaded = || -> rusqlite::Result<()> {
        let mut stmt = conn.prepare(
            "SELECT symbol_id, vector_kind, content_hash FROM embeddings_mv WHERE model = ?1",
        )?;
        let mapped = stmt.query_map([&env.model], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?.unwrap_or_default(),
            ))
        })?;
        for row in mapped {
            let (sid, kind, chash) = row?;
            existing.insert((sid, kind), chash);
        }
        Ok(())
    };
    if loaded().is_err() {
        return (0, 1);
    }

    let mut stale: Vec<(String, String, String, String)> = Vec::new();
    let mut emptied_docstring: Vec<String> = Vec::new();
    for r in rows {
        for kind in ["name", "docstring"] {
            let Ok(text) = mv_text_for_kind(r, kind, signatures.get(&r.id).map(String::as_str))
            else {
                continue;
            };
            if text.trim().is_empty() {
                if kind == "docstring" && existing.contains_key(&(r.id.clone(), kind.to_string())) {
                    emptied_docstring.push(r.id.clone());
                }
                continue;
            }
            let chash = chunk_hash(&text);
            if existing
                .get(&(r.id.clone(), kind.to_string()))
                .map(String::as_str)
                != Some(chash.as_str())
            {
                stale.push((r.id.clone(), kind.to_string(), text, chash));
            }
        }
    }

    let mut failed = 0usize;
    if !emptied_docstring.is_empty() {
        let purged = pin
            .write_lock()
            .map_err(|e| e.to_string())
            .and_then(|_guard| {
                let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
                for sid in &emptied_docstring {
                    tx.execute(
                        "DELETE FROM embeddings_mv
                     WHERE model = ?1 AND vector_kind = 'docstring' AND symbol_id = ?2",
                        rusqlite::params![env.model, sid],
                    )
                    .map_err(|e| e.to_string())?;
                }
                tx.commit().map_err(|e| e.to_string())
            });
        if purged.is_err() {
            failed += 1;
        }
    }

    if let Some(limit) = limit {
        stale.truncate(limit);
    }

    let mut embedded = 0usize;
    let now = now_iso();
    for batch in stale.chunks(batch_size) {
        let texts: Vec<String> = batch.iter().map(|(_, _, t, _)| t.clone()).collect();
        let Ok((blobs, _dim)) = embed_texts(env, &texts) else {
            failed += 1;
            continue;
        };
        let mut written = 0usize;
        let outcome = pin
            .write_lock()
            .map_err(|e| e.to_string())
            .and_then(|_guard| {
                let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
                for ((sid, kind, text, chash), blob) in batch.iter().zip(&blobs) {
                    let dim = (blob.len() / 4) as i64;
                    written += tx
                        .execute(
                            UPSERT_EMBEDDING_MV,
                            rusqlite::params![sid, env.model, kind, dim, blob, text, chash, now],
                        )
                        .map_err(|e| e.to_string())?;
                }
                tx.commit().map_err(|e| e.to_string())
            });
        match outcome {
            Ok(()) => embedded += written,
            Err(_) => failed += 1,
        }
    }
    (embedded, failed)
}

// --- knowledge corpus -----------------------------------------------------------

/// Counts reported by one knowledge-embed pass (`embed_knowledge` summary).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnowledgeEmbedSummary {
    pub model: String,
    pub embedded: usize,
    pub skipped: usize,
    pub total: usize,
}

/// Longest document text (title, description, body) sent for embedding.
const KNOWLEDGE_MAX_CHARS: usize = 16_000;

/// Consecutive single-document failures that read as a dead backend.
const KNOWLEDGE_MAX_CONSECUTIVE_FAILURES: usize = 3;

/// The backend stamp for embedding passes (`current_model()`).
pub fn current_model() -> Result<String, String> {
    Ok(resolve_embed_env()?.model)
}

/// The text of one knowledge or memory concept.
#[derive(Debug, Clone, Default)]
pub struct ConceptText {
    pub title: Option<String>,
    pub description: Option<String>,
    pub body: String,
}

/// The concept store the knowledge and memory passes read.
pub trait ConceptSource {
    /// Ids of the concepts under `prefix`.
    fn list(&self, prefix: &str) -> Vec<String>;
    /// The concept's text; None when it cannot be read.
    fn read(&self, concept_id: &str) -> Option<ConceptText>;
    /// Whether the concept's file exists; None when the id names no valid path.
    fn exists(&self, concept_id: &str) -> Option<bool>;
}

/// A knowledge document's embedded text: title, description, and body, capped.
fn knowledge_chunk(concept: &ConceptText) -> String {
    cap_chars(
        [
            concept.title.as_deref(),
            concept.description.as_deref(),
            Some(concept.body.as_str()),
        ]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" "),
        KNOWLEDGE_MAX_CHARS,
    )
}

/// Vectors for `texts` in order, a rejected text yielding None: a failed batch
/// is retried one text at a time, and a backend that rejects several texts in
/// a row re-raises its error.
fn embed_each(env: &EmbedEnv, texts: &[String]) -> Result<Vec<Option<Vec<u8>>>, String> {
    if let Ok((blobs, _dim)) = embed_texts(env, texts) {
        return Ok(blobs.into_iter().map(Some).collect());
    }
    let mut out: Vec<Option<Vec<u8>>> = Vec::with_capacity(texts.len());
    let mut consecutive_failures = 0usize;
    for text in texts {
        let one = embed_texts(env, std::slice::from_ref(text));
        match one {
            Ok((blobs, _dim)) if blobs.len() == 1 => {
                out.push(blobs.into_iter().next());
                consecutive_failures = 0;
            }
            Ok(_) => {
                out.push(None);
                consecutive_failures += 1;
            }
            Err(e) => {
                out.push(None);
                consecutive_failures += 1;
                if consecutive_failures >= KNOWLEDGE_MAX_CONSECUTIVE_FAILURES {
                    return Err(e);
                }
            }
        }
    }
    Ok(out)
}

/// Embed knowledge concepts missing or changed under the current model.
pub fn embed_knowledge(
    conn: &Connection,
    concepts: &dyn ConceptSource,
    batch_size: usize,
    mut progress: impl FnMut(usize, usize),
) -> Result<KnowledgeEmbedSummary, String> {
    if batch_size == 0 {
        return Err("batch_size must be >= 1".to_string());
    }
    let env = resolve_embed_env()?;
    let cids = concepts.list("knowledge/");
    if cids.is_empty() {
        return Ok(KnowledgeEmbedSummary {
            model: env.model,
            embedded: 0,
            skipped: 0,
            total: 0,
        });
    }
    // The stored chunk is the document's content hash: a replaced document re-embeds.
    let mut existing: HashMap<String, String> = HashMap::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT doc_id, chunk FROM knowledge_embeddings \
                 WHERE model = ?1 AND chunk_index = 0",
            )
            .map_err(|e| e.to_string())?;
        let mapped = stmt
            .query_map([&env.model], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;
        for row in mapped {
            let (doc_id, chunk) = row.map_err(|e| e.to_string())?;
            existing.insert(doc_id, chunk);
        }
    }
    let to_embed: Vec<(String, String)> = cids
        .iter()
        .filter_map(|cid| {
            let concept = concepts.read(cid)?;
            let chunk = knowledge_chunk(&concept);
            (!chunk.trim().is_empty()
                && existing.get(cid).map(String::as_str) != Some(chunk.as_str()))
            .then(|| (cid.clone(), chunk))
        })
        .collect();

    let total = to_embed.len();
    let mut embedded = 0usize;
    let now = now_iso();
    for (i, batch) in to_embed.chunks(batch_size).enumerate() {
        let texts: Vec<String> = batch.iter().map(|(_, c)| c.clone()).collect();
        let blobs = embed_each(&env, &texts)?;
        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        for ((cid, chunk), blob) in batch.iter().zip(&blobs) {
            let Some(blob) = blob else {
                continue;
            };
            let dim = (blob.len() / 4) as i64;
            tx.execute(
                "INSERT INTO knowledge_embeddings \
                 (doc_id, chunk_index, model, dim, vec, chunk, embedded_at) \
                 VALUES (?, 0, ?, ?, ?, ?, ?) \
                 ON CONFLICT(doc_id, chunk_index, model) DO UPDATE SET \
                 dim=excluded.dim, vec=excluded.vec, chunk=excluded.chunk, \
                 embedded_at=excluded.embedded_at",
                rusqlite::params![cid, env.model, dim, blob, chunk, now],
            )
            .map_err(|e| e.to_string())?;
            embedded += 1;
        }
        tx.commit().map_err(|e| e.to_string())?;
        progress(std::cmp::min((i + 1) * batch_size, total), total);
    }

    Ok(KnowledgeEmbedSummary {
        model: env.model,
        embedded,
        skipped: total - embedded,
        total,
    })
}

// --- memory corpus ---------------------

/// Cap on how many chunks one memory body contributes.
const MAX_MEMORY_CHUNKS: usize = 5;

/// Split a titled memory body into bounded embeddable chunks (`chunk_memory_body`).
pub fn chunk_memory_body(concept: &ConceptText) -> Vec<String> {
    let body = concept.body.as_str();
    // re.split(r"\n(?=Why:|How to apply:)"): a part boundary before each
    // Why:/How to apply: line (the newline is consumed by the split).
    let lines: Vec<&str> = body.split('\n').collect();
    let mut parts: Vec<String> = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 && (line.starts_with("Why:") || line.starts_with("How to apply:")) {
            parts.push(current.join("\n"));
            current.clear();
        }
        current.push(line);
    }
    parts.push(current.join("\n"));
    let mut parts: Vec<String> = parts.into_iter().filter(|p| !p.trim().is_empty()).collect();
    if parts.len() < 2 {
        parts = body
            .split("\n\n")
            .map(str::to_string)
            .filter(|p| !p.trim().is_empty())
            .collect();
    }
    if parts.is_empty() {
        parts = vec![body.to_string()];
    }
    let header = concept.title.clone().unwrap_or_default();
    let mut chunks: Vec<String> = Vec::new();
    for (i, part) in parts.iter().take(MAX_MEMORY_CHUNKS).enumerate() {
        let text = if i == 0 {
            format!("{header} {part}").trim().to_string()
        } else {
            part.trim().to_string()
        };
        if !text.is_empty() {
            chunks.push(text);
        }
    }
    if chunks.is_empty() && !header.is_empty() {
        chunks.push(header);
    }
    chunks
}

/// Embed selected memory concepts in one batch and replace their rows
/// (`embed_memory_concepts`).
pub fn embed_memory_concepts(
    conn: &Connection,
    concepts: &dyn ConceptSource,
    concept_ids: &[String],
) -> Result<usize, String> {
    let env = resolve_embed_env()?;
    let model = env.model.clone();
    let now = now_iso();
    let mut plan: Vec<(String, Vec<String>)> = Vec::new();
    for cid in concept_ids {
        let Some(concept) = concepts.read(cid) else {
            continue; // deleted/moved since being queued -- nothing to embed
        };
        let chunks = chunk_memory_body(&concept);
        if !chunks.is_empty() {
            plan.push((cid.clone(), chunks));
        }
    }
    if plan.is_empty() {
        return Ok(0);
    }
    let all_chunks: Vec<String> = plan
        .iter()
        .flat_map(|(_, chunks)| chunks.iter().cloned())
        .collect();
    let (blobs, _dim) = embed_texts(&env, &all_chunks)?;
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let mut offset = 0usize;
    let mut embedded = 0usize;
    for (cid, chunks) in &plan {
        tx.execute(
            "DELETE FROM memory_embeddings WHERE doc_id = ?1 AND model = ?2",
            rusqlite::params![cid, model],
        )
        .map_err(|e| e.to_string())?;
        for (idx, (chunk, blob)) in chunks
            .iter()
            .zip(&blobs[offset..offset + chunks.len()])
            .enumerate()
        {
            let dim = (blob.len() / 4) as i64;
            tx.execute(
                "INSERT INTO memory_embeddings \
                 (doc_id, chunk_index, model, dim, vec, chunk, embedded_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params![cid, idx as i64, model, dim, blob, chunk, now],
            )
            .map_err(|e| e.to_string())?;
        }
        offset += chunks.len();
        embedded += 1;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(embedded)
}

/// Backfill memory concepts missing embeddings under the current model.
pub fn embed_memory(
    conn: &Connection,
    concepts: &dyn ConceptSource,
    batch_size: usize,
) -> Result<KnowledgeEmbedSummary, String> {
    let env = resolve_embed_env()?;
    let model = env.model.clone();
    let cids = concepts.list("memory/");
    if cids.is_empty() {
        return Ok(KnowledgeEmbedSummary {
            model,
            embedded: 0,
            skipped: 0,
            total: 0,
        });
    }
    let mut existing: HashSet<String> = HashSet::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT doc_id FROM memory_embeddings \
                 WHERE model = ?1 AND chunk_index = 0",
            )
            .map_err(|e| e.to_string())?;
        let mapped = stmt
            .query_map([&model], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        for row in mapped {
            existing.insert(row.map_err(|e| e.to_string())?);
        }
    }
    let to_embed: Vec<String> = cids
        .iter()
        .filter(|cid| !existing.contains(*cid))
        .cloned()
        .collect();
    let total = to_embed.len();
    let mut embedded = 0usize;
    for batch in to_embed.chunks(batch_size.max(1)) {
        embedded += embed_memory_concepts(conn, concepts, batch)?;
    }
    Ok(KnowledgeEmbedSummary {
        model,
        embedded,
        skipped: total - embedded,
        total,
    })
}

/// Delete memory embeddings whose concepts are gone, skipping unreadable ones.
pub fn reap_orphaned_memory_embeddings(
    conn: &Connection,
    concepts: &dyn ConceptSource,
) -> Result<usize, String> {
    let mut doc_ids: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT DISTINCT doc_id FROM memory_embeddings")
            .map_err(|e| e.to_string())?;
        let mapped = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        mapped
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?
    };
    doc_ids.sort();
    let mut orphaned: Vec<String> = Vec::new();
    for cid in &doc_ids {
        // Only a missing file reads as absent; unreadable concepts are kept.
        if concepts.exists(cid) == Some(false) {
            orphaned.push(cid.clone());
        }
    }
    if orphaned.is_empty() {
        return Ok(0);
    }
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let mut deleted = 0usize;
    for cid in &orphaned {
        deleted += tx
            .execute(
                "DELETE FROM memory_embeddings WHERE doc_id = ?1",
                rusqlite::params![cid],
            )
            .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(deleted)
}

// --- orphan reap -----------------------------------------------------------------

fn purge_embedding_rows(conn: &Connection, where_sql: &str) -> Result<usize, String> {
    let mut doomed: HashMap<String, Vec<i64>> = HashMap::new();
    let ann_on = cairn_embed::ann_backend_enabled();
    if ann_on {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT model, rowid FROM embeddings WHERE {where_sql}"
            ))
            .map_err(|e| e.to_string())?;
        let mapped = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .map_err(|e| e.to_string())?;
        for row in mapped {
            let (model, rowid) = row.map_err(|e| e.to_string())?;
            doomed.entry(model).or_default().push(rowid);
        }
    }

    let deleted = conn
        .execute(&format!("DELETE FROM embeddings WHERE {where_sql}"), [])
        .map_err(|e| e.to_string())?;
    if ann_on {
        for (model, rowids) in &doomed {
            let _ = vec0::delete_index_rows(conn, model, rowids);
        }
    }
    Ok(deleted)
}

/// Delete base and multi-vector embedding rows whose symbols no longer exist.
pub fn reap_orphaned_embeddings(conn: &Connection) -> Result<usize, String> {
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let reaped = purge_embedding_rows(&tx, "symbol_id NOT IN (SELECT id FROM symbols)")?;
    let reaped_mv = tx
        .execute(
            "DELETE FROM embeddings_mv WHERE symbol_id NOT IN (SELECT id FROM symbols)",
            [],
        )
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(reaped + reaped_mv)
}

// --- term_df -----------------------------------------------------------------

/// Rebuild deterministic per-corpus token statistics (fts5vocab path with a
/// scan fallback); returns the number of term rows written.
pub fn rebuild_term_df(conn: &Connection) -> Result<usize, String> {
    let n_symbols: i64 = conn
        .query_row("SELECT COUNT(*) FROM symbols", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    match rebuild_term_df_vocab(conn, n_symbols) {
        Ok(Some(written)) if !(written == 0 && n_symbols > 0) => Ok(written),
        _ => rebuild_term_df_scan(conn, n_symbols),
    }
}

fn rebuild_term_df_vocab(
    conn: &Connection,
    n_symbols: i64,
) -> Result<Option<usize>, rusqlite::Error> {
    conn.execute_batch("BEGIN")?;
    let result = (|| -> rusqlite::Result<usize> {
        conn.execute_batch(
            "CREATE VIRTUAL TABLE IF NOT EXISTS temp.term_df_vocab
             USING fts5vocab(main, symbols_fts, row)",
        )?;
        conn.execute("DELETE FROM term_df", [])?;
        conn.execute(
            "INSERT INTO term_df (token, symbol_df, n_symbols)
             SELECT term, doc, ?1 FROM temp.term_df_vocab",
            [n_symbols],
        )
    })();
    let _ = conn.execute_batch("DROP TABLE IF EXISTS temp.term_df_vocab");
    match result {
        Ok(written) => {
            let _ = conn.execute_batch("COMMIT");
            Ok(Some(written))
        }
        Err(_) => {
            let _ = conn.execute_batch("ROLLBACK");
            Ok(None)
        }
    }
}

fn unicode61_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    for ch in text.to_lowercase().chars() {
        if ch.is_alphanumeric() {
            cur.push(ch);
        } else if !cur.is_empty() {
            tokens.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

fn rebuild_term_df_scan(conn: &Connection, n_symbols: i64) -> Result<usize, String> {
    let mut stmt = conn
        .prepare("SELECT rowid, name, qualified_name, docstring FROM symbols")
        .map_err(|e| e.to_string())?;
    let mapped = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut df: BTreeMap<String, BTreeSet<i64>> = BTreeMap::new();
    for row in mapped {
        let (rowid, name, qname, doc) = row.map_err(|e| e.to_string())?;
        let text = [name, qname, doc]
            .into_iter()
            .flatten()
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        for token in unicode61_tokens(&text) {
            df.entry(token).or_default().insert(rowid);
        }
    }

    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM term_df", [])
        .map_err(|e| e.to_string())?;
    {
        let mut insert = tx
            .prepare("INSERT INTO term_df (token, symbol_df, n_symbols) VALUES (?1, ?2, ?3)")
            .map_err(|e| e.to_string())?;
        for (token, ids) in &df {
            insert
                .execute(rusqlite::params![token, ids.len() as i64, n_symbols])
                .map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(df.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row() -> EmbedRow {
        EmbedRow {
            id: "s1".into(),
            name: "greet".into(),
            qualified_name: Some("Greeter.greet".into()),
            kind: "method".into(),
            docstring: Some("  Returns a greeting.  ".into()),
            line_start: Some(4),
            parameters: Some("(name)".into()),
            return_type: Some("str".into()),
            parent_scope: Some("Greeter".into()),
            imports_summary: Some("os, re".into()),
            body: Some("return f\"Hello, {name}!\"".into()),
            file_path: Some("src/greet.py".into()),
            repo: Some("demo".into()),
            existing_hash: None,
        }
    }

    #[test]
    fn chunk_variant_b_assembles_scope_header_signature_and_meta() {
        let sig = Some("def greet(self, name):");
        assert_eq!(
            chunk_for_symbol(&row(), sig, None, DEFAULT_MAX_TOKENS),
            "File: src/greet.py\n\
             Enclosing Scope: Greeter\n\
             Imports: os, re\n\
             method Greeter.greet\n\
             Signature: def greet(self, name):\n\
             Parameters: (name)\n\
             Return Type: str\n\
             Docstring: Returns a greeting."
        );
    }

    #[test]
    fn chunk_variant_a_keeps_first_signature_line_and_doc_only() {
        let chunk = chunk_for_symbol(
            &row(),
            Some("def greet(self, name):"),
            Some("A"),
            DEFAULT_MAX_TOKENS,
        );
        assert_eq!(
            chunk,
            "File: src/greet.py\n\
             Enclosing Scope: Greeter\n\
             Imports: os, re\n\
             method Greeter.greet\n\
             def greet(self, name):\n\
             Returns a greeting."
        );
    }

    #[test]
    fn chunk_drop_scope_variants_remove_extras_but_keep_the_file_line() {
        let sig = Some("def greet(self, name):");
        let b_no_scope = chunk_for_symbol(&row(), sig, Some("B_NO_SCOPE"), DEFAULT_MAX_TOKENS);
        assert!(b_no_scope.starts_with("File: src/greet.py\nmethod Greeter.greet"));
        assert!(!b_no_scope.contains("Enclosing Scope"));
        assert!(!b_no_scope.contains("Imports:"));
        let identities = chunk_for_symbol(&row(), sig, Some("B_IDENTITIES"), DEFAULT_MAX_TOKENS);
        for dropped in ["Enclosing Scope", "Imports:", "Parameters", "Return Type"] {
            assert!(
                !identities.contains(dropped),
                "B_IDENTITIES drops {dropped}"
            );
        }
        // The signature line and docstring stay (only the meta rows are gated).
        assert!(identities.contains("Signature: def greet(self, name):"));
        assert!(identities.contains("Docstring: Returns a greeting."));
    }

    #[test]
    fn chunk_c_trim_caps_the_body_prefix_at_half_the_budget() {
        let mut r = row();
        r.body = Some("x".repeat(1200));
        let chunk = chunk_for_symbol(&r, None, Some("C_TRIM"), DEFAULT_MAX_TOKENS);
        let body_at = chunk.find("Body:\n").expect("body section");
        assert_eq!(
            chunk[body_at..].len(),
            "Body:\n".len() + DEFAULT_MAX_TOKENS * 4 / 2
        );
    }

    #[test]
    fn chunk_truncation_counts_chars_not_bytes() {
        let mut r = row();
        r.docstring = Some("é".repeat(DEFAULT_MAX_TOKENS * 4 + 10));
        let chunk = chunk_for_symbol(&r, None, Some("A"), DEFAULT_MAX_TOKENS);
        assert_eq!(chunk.chars().count(), DEFAULT_MAX_TOKENS * 4);
    }

    #[test]
    fn chunk_falls_back_to_qualified_name_then_kind() {
        let mut r = row();
        r.docstring = None;
        r.body = None;
        // B_IDENTITIES drops the meta rows; the scope header stays while the
        // file path exists.
        let chunk = chunk_for_symbol(&r, Some(""), Some("B_IDENTITIES"), DEFAULT_MAX_TOKENS);
        assert_eq!(chunk, "File: src/greet.py\nmethod Greeter.greet");
        r.file_path = None;
        r.qualified_name = None;
        r.kind = String::new();
        let chunk = chunk_for_symbol(&r, Some(""), Some("B_IDENTITIES"), DEFAULT_MAX_TOKENS);
        assert_eq!(chunk, "greet");
    }

    #[test]
    fn mv_texts_split_name_and_docstring_kinds() {
        assert_eq!(
            name_text_for_symbol(&row(), Some("def greet(self, name):\n    pass")),
            "method Greeter.greet\ndef greet(self, name):"
        );
        assert_eq!(docstring_text_for_symbol(&row()), "Returns a greeting.");
        assert!(matches!(
            mv_text_for_kind(&row(), "body", None),
            Err(msg) if msg.contains("unknown vector_kind")
        ));
    }

    #[test]
    fn name_text_caps_a_minified_declaration_line_like_the_base_text() {
        let line = "x".repeat(10_000);
        let text = name_text_for_symbol(&row(), Some(&line));
        assert!(text.starts_with("method Greeter.greet\n"), "{text}");
        assert_eq!(text.chars().count(), DEFAULT_MAX_TOKENS * 4);
    }

    #[test]
    fn unicode61_tokens_mirror_the_approximation() {
        assert_eq!(
            unicode61_tokens("Foo_bar bazQux 42 é-name"),
            vec!["foo", "bar", "bazqux", "42", "é", "name"]
        );
        assert!(unicode61_tokens("   ").is_empty());
    }

    #[test]
    fn rebuild_term_df_prefers_the_vocab_path_and_matches_the_scan() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "cairn-embed-term-df-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("t.kg");
        let conn = cairn_store::conn::open_writable(&path).expect("open");
        cairn_store::schema::apply_schema(&conn).expect("schema");
        conn.execute_batch(
            "INSERT INTO repos (id, name, path, language) VALUES ('r', 'r', '.', 'python');
             INSERT INTO files (id, repo_id, path, language) VALUES
               ('f1', 'r', 'a.py', 'python');
             INSERT INTO symbols (id, file_id, name, qualified_name, kind) VALUES
               ('s1', 'f1', 'Alpha', 'demo.Alpha', 'class'),
               ('s2', 'f1', 'beta', NULL, 'function');",
        )
        .expect("symbols");

        let vocab_written = rebuild_term_df(&conn).expect("vocab rebuild");
        let vocab_rows = rows(&conn);
        assert!(vocab_written > 0);

        // The scan fallback must reproduce the vocab path's rows exactly.
        let scan_written = rebuild_term_df_scan(&conn, 2).expect("scan rebuild");
        assert_eq!(scan_written, vocab_written);
        assert_eq!(rows(&conn), vocab_rows);

        assert_eq!(
            vocab_rows,
            vec![
                ("alpha".to_string(), "1".to_string(), "2".to_string()),
                ("beta".to_string(), "1".to_string(), "2".to_string()),
                ("demo".to_string(), "1".to_string(), "2".to_string()),
            ]
        );
        drop(conn);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    fn rows(conn: &Connection) -> Vec<(String, String, String)> {
        let mut stmt = conn
            .prepare("SELECT token, symbol_df, n_symbols FROM term_df ORDER BY token")
            .expect("select");
        let mapped = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?.to_string(),
                    r.get::<_, i64>(2)?.to_string(),
                ))
            })
            .expect("query");
        mapped.map(|r| r.expect("row")).collect()
    }

    fn mem_concept(title: &str, body: &str) -> ConceptText {
        ConceptText {
            title: Some(title.into()),
            body: body.into(),
            ..Default::default()
        }
    }

    #[test]
    fn chunk_memory_body_splits_headers_and_caps_chunks() {
        let c = mem_concept("Titled", "Intro\nWhy: the reason\nHow to apply: the rule\n");
        assert_eq!(
            chunk_memory_body(&c),
            vec!["Titled Intro", "Why: the reason", "How to apply: the rule"]
        );
        let long = "p0\n".to_string() + &["Why: p\n"; 8].concat();
        assert_eq!(chunk_memory_body(&mem_concept("H", &long)).len(), 5);
        assert_eq!(
            chunk_memory_body(&mem_concept("Only Title", "")),
            vec!["Only Title"]
        );
        assert!(chunk_memory_body(&mem_concept("", "")).is_empty());
    }

    #[test]
    fn knowledge_chunk_caps_the_document_text() {
        let concept = ConceptText {
            title: Some("Long".into()),
            body: "x".repeat(KNOWLEDGE_MAX_CHARS * 3),
            ..Default::default()
        };
        let chunk = knowledge_chunk(&concept);
        assert_eq!(chunk.chars().count(), KNOWLEDGE_MAX_CHARS);
        assert!(chunk.starts_with("Long "), "{chunk}");
    }
}
