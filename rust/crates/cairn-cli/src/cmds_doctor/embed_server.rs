//! Embedding server checks: reachability, model listing, vector parity.

use std::time::Duration;

use rusqlite::Connection;
use serde_json::{Value, json};

use super::store_checks::other_embedding_models;
use super::{CheckResult, FAIL, PASS, WARN, query_i64, result};

const PARITY_GATE: f64 = 0.98;
const PARITY_SAMPLE_LIMIT: i64 = 16;
const SERVER_FAMILY: [&str; 3] = ["server", "omlx", "ollama"];

pub(super) fn check_embed_server(conn: &Connection) -> Vec<CheckResult> {
    use cairn_query::tools_search;
    let configured = tools_search::backend_name();
    if !SERVER_FAMILY.contains(&configured.as_str()) {
        return vec![result(
            "embed_server",
            PASS,
            format!("disabled by config (CAIRN_EMBED_BACKEND={configured})"),
            None,
        )];
    }

    let mut results = Vec::new();
    let base = match tools_search::server_base_url(&configured) {
        Ok(base) => base.trim_end_matches('/').to_string(),
        Err(e) => {
            results.push(result(
                "embed_server",
                FAIL,
                e,
                Some(
                    "set CAIRN_EMBED_BASE_URL to an OpenAI-compatible /v1 URL, \
                     or use the omlx/ollama presets"
                        .to_string(),
                ),
            ));
            return results;
        }
    };
    let model = tools_search::server_model();

    let (ids, has_model) = match fetch_model_listing(&base) {
        Ok(listing) => listing,
        Err(reason) => {
            results.push(result(
                "embed_server",
                FAIL,
                reason,
                Some(format!(
                    "start the embedding server and verify GET {base}/models lists \
                     the model with the configured CAIRN_EMBED_API_KEY (presets: \
                     omlx http://127.0.0.1:8000/v1, ollama http://127.0.0.1:11434/v1)"
                )),
            ));
            return results;
        }
    };
    if !has_model {
        let available = if ids.is_empty() {
            "<none>".to_string()
        } else {
            ids.join(", ")
        };
        results.push(result(
            "embed_server",
            FAIL,
            format!("configured model '{model}' not served; available: {available}"),
            Some("serve the model or set CAIRN_EMBED_SERVER_MODEL to a served id".to_string()),
        ));
        return results;
    }

    // Parity: sample stored chunks under the stamp and compare against the
    // server's fresh vectors.
    let stamp = tools_search::semantic_env(None).model;
    let mut parity_note = "parity vacuous (no stored rows under this stamp)".to_string();
    match check_parity(conn, &stamp, &base, &model) {
        Ok(ParityOutcome::Passed(mean)) => {
            parity_note = format!("parity {mean:.4} over {PARITY_SAMPLE_LIMIT} stored chunk(s)");
        }
        Ok(ParityOutcome::Vacuous) => {
            let other_emb_n = query_i64(
                conn,
                "SELECT COUNT(*) FROM embeddings WHERE model != ?1",
                &[&stamp],
                0,
            );
            if other_emb_n > 0 {
                let stamps = other_embedding_models(conn, &stamp);
                results.push(result(
                    "embed_server",
                    WARN,
                    format!(
                        "no stored embeddings under configured stamp '{stamp}', but {other_emb_n} \
                         row(s) exist under stale model stamp(s): {}",
                        stamps.join(", ")
                    ),
                    Some("re-embed with `cairn embed` to align stored vectors".to_string()),
                ));
                return results;
            }
        }
        Ok(ParityOutcome::Failed(reason)) => {
            results.push(result(
                "embed_server",
                WARN,
                format!("parity sample failed ({PARITY_SAMPLE_LIMIT} chunk(s) sampled): {reason}"),
                Some("re-embed with `cairn embed` to realign stored vectors".to_string()),
            ));
            return results;
        }
        Err(e) => {
            results.push(result(
                "embed_server",
                WARN,
                format!("parity sample failed to run: {e}"),
                Some("re-run `cairn doctor` once the embedding server is stable".to_string()),
            ));
            return results;
        }
    }

    match embed_ping(&base, &model) {
        Ok(latency) => {
            let netloc = netloc_of(&base);
            results.push(result(
                "embed_server",
                PASS,
                format!(
                    "server ok: {netloc} model '{model}', embed latency {latency}, {parity_note}"
                ),
                None,
            ));
        }
        Err(e) => {
            results.push(result(
                "embed_server",
                FAIL,
                format!("embed request failed: {e}"),
                Some(format!(
                    "verify the server serves POST {base}/embeddings with model '{model}'"
                )),
            ));
        }
    }
    results
}

fn netloc_of(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    rest.split(['/', '?', '#'])
        .next()
        .unwrap_or(rest)
        .replace(['[', ']'], "")
}

fn split_base_url(base: &str) -> Option<(String, u16, String)> {
    let (scheme, rest) = base.split_once("://")?;
    if scheme != "http" {
        return None;
    }
    let (authority, path) = rest.split_once('/').map_or((rest, ""), |(a, p)| (a, p));
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => {
            (h.to_string(), p.parse::<u16>().ok()?)
        }
        _ => (authority.to_string(), 80),
    };
    Some((host, port, format!("/{path}")))
}

/// `Authorization: Bearer <key>` when an embedding API key is configured.
fn bearer_header() -> Option<String> {
    cairn_query::tools_search::config_value("CAIRN_EMBED_API_KEY")
        .map(|key| format!("Authorization: Bearer {key}"))
}

/// GET {base}/models -> (ids, configured model listed); the error says why not.
fn fetch_model_listing(base: &str) -> Result<(Vec<String>, bool), String> {
    let (host, port, prefix) = split_base_url(base)
        .ok_or_else(|| format!("{base} is not an http URL; the doctor probe is http-only"))?;
    let auth = bearer_header();
    let headers: Vec<&str> = auth.iter().map(String::as_str).collect();
    let reply = cairn_query::http::request(
        &host,
        port,
        "GET",
        &format!("{prefix}/models"),
        None,
        &headers,
        Duration::from_secs(10),
    )
    .map_err(|_| format!("embedding server unreachable (GET {base}/models failed)"))?;
    if reply.status != 200 {
        return Err(format!(
            "embedding server rejected the model listing (HTTP {}; check CAIRN_EMBED_API_KEY)",
            reply.status
        ));
    }
    let ids: Vec<String> = serde_json::from_slice::<Value>(&reply.body)
        .ok()
        .and_then(|parsed| {
            parsed.get("data").and_then(Value::as_array).map(|entries| {
                entries
                    .iter()
                    .filter_map(|e| e.get("id").and_then(Value::as_str).map(String::from))
                    .collect()
            })
        })
        .ok_or_else(|| "embedding server returned a malformed model listing".to_string())?;
    let model = cairn_query::tools_search::server_model();
    let has_model = ids.iter().any(|id| id == &model);
    Ok((ids, has_model))
}

/// POST {base}/embeddings with `texts`; returns one float vector per text.
fn embed_vectors(base: &str, model: &str, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
    let (host, port, prefix) = split_base_url(base)
        .ok_or_else(|| format!("{base} is not an http URL; the doctor probe is http-only"))?;
    let payload = json!({ "model": model, "input": texts }).to_string();
    let auth = bearer_header();
    let headers: Vec<&str> = auth.iter().map(String::as_str).collect();
    let reply = cairn_query::http::request(
        &host,
        port,
        "POST",
        &format!("{prefix}/embeddings"),
        Some(&payload),
        &headers,
        Duration::from_secs(30),
    )?;
    if reply.status != 200 {
        return Err(format!(
            "embedding server rejected the request (HTTP {})",
            reply.status
        ));
    }
    let body_text = String::from_utf8_lossy(&reply.body).into_owned();
    let parsed: Value = serde_json::from_slice(&reply.body).map_err(|_| {
        let prefix: String = body_text.chars().take(120).collect();
        format!("embedding server returned malformed response: {prefix}")
    })?;
    let mut data: Vec<(i64, Vec<f32>)> = parsed
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            let prefix: String = body_text.chars().take(120).collect();
            format!("embedding server returned malformed response: {prefix}")
        })?
        .iter()
        .filter_map(|entry| {
            let index = entry.get("index")?.as_i64()?;
            let vector: Vec<f32> = entry
                .get("embedding")?
                .as_array()?
                .iter()
                .filter_map(Value::as_f64)
                .map(|f| f as f32)
                .collect();
            Some((index, vector))
        })
        .collect();
    if data.len() != texts.len() {
        return Err(format!(
            "embedding server returned {} vectors for {} inputs",
            data.len(),
            texts.len()
        ));
    }
    data.sort_by_key(|(index, _)| *index);
    Ok(data.into_iter().map(|(_, vector)| vector).collect())
}

fn embed_ping(base: &str, model: &str) -> Result<String, String> {
    let start = std::time::Instant::now();
    embed_vectors(base, model, &["ping".to_string()])?;
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    Ok(ms_bucket(ms))
}

fn ms_bucket(ms: f64) -> String {
    for (bound, label) in [
        (10.0, "0-10ms"),
        (100.0, "10-100ms"),
        (1000.0, "100-1000ms"),
    ] {
        if ms < bound {
            return label.to_string();
        }
    }
    ">1000ms".to_string()
}

enum ParityOutcome {
    Vacuous,
    Passed(f64),
    Failed(String),
}

/// Parity-check sampled stored chunks; Err = the sample could not run.
fn check_parity(
    conn: &Connection,
    stamp: &str,
    base: &str,
    model: &str,
) -> Result<ParityOutcome, String> {
    let rows: Vec<(String, Vec<u8>)> = {
        let mut stmt = conn
            .prepare("SELECT chunk, vec FROM embeddings WHERE model = ?1 ORDER BY rowid LIMIT ?2")
            .map_err(|e| e.to_string())?;
        let mapped = stmt
            .query_map(rusqlite::params![stamp, PARITY_SAMPLE_LIMIT], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
            })
            .map_err(|e| e.to_string())?;
        mapped
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?
    };
    if rows.is_empty() {
        return Ok(ParityOutcome::Vacuous);
    }
    let chunks: Vec<String> = rows.iter().map(|(chunk, _)| chunk.clone()).collect();
    let vectors = embed_vectors(base, model, &chunks)?;
    let stored: Vec<Vec<f32>> = rows
        .iter()
        .map(|(_, blob)| crate::parity::decode_f32(blob))
        .collect();
    let mean = match crate::parity::mean_cosine(&stored, &vectors) {
        Ok(mean) => mean,
        Err(reason) => return Ok(ParityOutcome::Failed(reason)),
    };
    if mean >= PARITY_GATE {
        Ok(ParityOutcome::Passed(mean))
    } else {
        Ok(ParityOutcome::Failed(format!(
            "mean_cosine {mean:.4} below gate {PARITY_GATE}"
        )))
    }
}
