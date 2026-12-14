//! Embedding backends and their configuration: the hash embedder, the
//! OpenAI-compatible embeddings server, and in-process bge-m3.

use std::collections::HashSet;
use std::env;
use std::path::PathBuf;
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::http::HttpReply;

#[cfg(feature = "local-embed")]
pub mod embed_native;
pub mod http;
pub mod rerank_native;

/// Env-mutating embedding tests serialize here; values restore after the body.
#[cfg(test)]
pub(crate) static EMBED_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

// --- embedding knobs --------------------------------------------------------

/// Model stamp of the deterministic hash backend.
pub const HASH_MODEL: &str = "hash-256-v1";

/// Dimensionality of the hash fallback embedder.
pub const DEFAULT_DIM: usize = 256;

/// Row stamp of the in-process bge-m3 backend; ungated so feature-off
/// builds still count and reap native rows embedded elsewhere.
pub const NATIVE_MODEL: &str = "native/BAAI/bge-m3";

/// HuggingFace model id behind [`NATIVE_MODEL`].
pub const NATIVE_HF_MODEL_ID: &str = "BAAI/bge-m3";

/// Knob value resolved env > config file > None (the `get_config_value` chain).
pub fn config_value(name: &str) -> Option<String> {
    if let Ok(raw) = env::var(name) {
        let raw = raw.trim().to_string();
        if !raw.is_empty() {
            return Some(raw);
        }
    }
    let file = cairn_home()?.join("config.json");
    let raw = std::fs::read_to_string(file).ok()?;
    let parsed: serde_json::Value = serde_json::from_str(&raw).ok()?;
    parsed
        .get(name)?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// True when `CAIRN_TELEMETRY` resolves (env > config.json) to `"off"`; defaults to `false` (on).
pub fn telemetry_off() -> bool {
    config_value("CAIRN_TELEMETRY").is_some_and(|v| v.trim().eq_ignore_ascii_case("off"))
}

/// Effective CAIRN_HOME: the env value when set, else `~/.cairn`.
pub fn cairn_home() -> Option<PathBuf> {
    cairn_store::paths::cairn_home()
}

/// Backend name resolved env > config file > `local`.
pub fn backend_name() -> String {
    config_value("CAIRN_EMBED_BACKEND")
        .unwrap_or_else(|| "local".to_string())
        .to_lowercase()
}

/// Embedding-server preset base URLs (`omlx`/`ollama` aliases).
fn server_preset_base_url(name: &str) -> Option<&'static str> {
    match name {
        "omlx" => Some("http://127.0.0.1:8000/v1"),
        "ollama" => Some("http://127.0.0.1:11434/v1"),
        _ => None,
    }
}

/// Active server base URL (config override, then the `omlx`/`ollama` preset).
pub fn server_base_url(name: &str) -> Result<String, String> {
    if let Some(configured) = config_value("CAIRN_EMBED_BASE_URL") {
        parse_http_url(&configured).map_err(|e| format!("CAIRN_EMBED_BASE_URL: {e}"))?;
        return Ok(configured);
    }
    if let Some(preset) = server_preset_base_url(name) {
        return Ok(preset.to_string());
    }
    Err("CAIRN_EMBED_BACKEND=server requires CAIRN_EMBED_BASE_URL \
         (an OpenAI-compatible base URL ending in /v1); \
         or use the 'omlx'/'ollama' presets"
        .to_string())
}

/// Adopted or configured server model id (the transport id, not the row stamp).
pub fn server_model() -> String {
    config_value("CAIRN_EMBED_SERVER_MODEL").unwrap_or_else(|| "bge-m3".to_string())
}

/// Model stamp for the resolved server backend; vec0 table names derive from it.
pub fn server_model_stamp(name: &str) -> Result<String, String> {
    if let Some(stamp) = config_value("CAIRN_EMBED_MODEL_STAMP") {
        return Ok(stamp);
    }
    let base = server_base_url(name)?;
    Ok(format!("server/{}/{}", netloc_of(&base), server_model()))
}

fn netloc_of(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    authority.replace(['[', ']'], "")
}

// --- the resolved per-call environment ---------------------------------------

/// Effective embedding backend after availability probing and fallback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EffectiveBackend {
    Hash,
    Server,
    Native,
    Unavailable,
}

/// Knobs one semantic-search call resolves before running.
pub struct SemanticEnv {
    pub fusion_enabled: bool,
    pub backend: EffectiveBackend,
    /// `effective == hash && name in {local, native}` — provenance labeling.
    pub hash_fallback: bool,
    /// `name == native && effective == hash` — the model cache is cold.
    pub native_cold: bool,
    pub model: String,
    pub rerank_on: bool,
    pub rerank_override: Option<bool>,
    pub reranker_available: bool,
    pub ann_enabled: bool,
    pub min_margin: f64,
    pub server_base_url: Option<String>,
    pub server_api_key: Option<String>,
}

fn env_flag_raw(name: &str) -> Option<bool> {
    let raw = env::var(name).ok()?.trim().to_ascii_lowercase();
    match raw.as_str() {
        "0" | "false" | "off" => Some(false),
        "1" | "true" | "on" => Some(true),
        _ => None,
    }
}

/// The persistent marker that enables reranking after a successful download.
fn rerank_marker_enabled() -> bool {
    cairn_home()
        .map(|home| home.join("rerank_enabled").exists())
        .unwrap_or(false)
}

/// Whether the rerank stage is requested by env/marker (availability is separate).
pub fn rerank_enabled() -> bool {
    match env_flag_raw("CAIRN_RERANK") {
        Some(flag) => flag,
        None => rerank_marker_enabled(),
    }
}

/// Whether a cross-encoder reranker can run (local-embed feature builds).
pub fn reranker_available() -> bool {
    cfg!(feature = "local-embed")
}

fn rerank_min_margin() -> f64 {
    const DEFAULT: f64 = 0.45;
    match env::var("CAIRN_RERANK_MIN_MARGIN") {
        Err(_) => DEFAULT,
        Ok(raw) if raw.trim().is_empty() => DEFAULT,
        Ok(raw) => raw
            .trim()
            .parse::<f64>()
            .map_or(DEFAULT, |v| v.clamp(0.0, 1.0)),
    }
}

/// ANN on unless `CAIRN_ANN_BACKEND` opts out (sqlite-vec is statically linked).
pub fn ann_backend_enabled() -> bool {
    match config_value("CAIRN_ANN_BACKEND") {
        Some(v) => v.eq_ignore_ascii_case("sqlite-vec"),
        None => true,
    }
}

fn fusion_enabled() -> bool {
    env::var("CAIRN_FUSION").map(|v| v != "0").unwrap_or(true)
}

/// Resolve a configured backend name to its effective form, with the server base URL when one resolved.
pub fn resolve_backend(name: &str) -> (EffectiveBackend, Option<String>) {
    match name {
        "hash" | "local" => (EffectiveBackend::Hash, None),
        "native" => native_resolution(),
        "server" | "omlx" | "ollama" => {
            let Ok(base) = server_base_url(name) else {
                return (EffectiveBackend::Unavailable, None);
            };
            let api_key = config_value("CAIRN_EMBED_API_KEY");
            if probe_server(&base, &server_model(), api_key.as_deref()) {
                (EffectiveBackend::Server, Some(base))
            } else {
                (EffectiveBackend::Unavailable, None)
            }
        }
        // Unknown names resolve to local semantics.
        _ => (EffectiveBackend::Hash, None),
    }
}

/// The native arm: feature-off builds reject the name; feature-on builds
/// probe the model cache — a cold cache resolves the hash fallback so both
/// legs degrade identically.
fn native_resolution() -> (EffectiveBackend, Option<String>) {
    #[cfg(feature = "local-embed")]
    {
        if crate::embed_native::model_cached() {
            (EffectiveBackend::Native, None)
        } else {
            (EffectiveBackend::Hash, None)
        }
    }
    #[cfg(not(feature = "local-embed"))]
    {
        (EffectiveBackend::Unavailable, None)
    }
}

/// Resolve every knob one semantic-search call needs; `rerank` is the tool arg.
pub fn semantic_env(rerank: Option<bool>) -> SemanticEnv {
    let name = backend_name();
    let (backend, server_base_url) = resolve_backend(&name);
    build_semantic_env(&name, backend, server_base_url, rerank)
}

/// Resolve semantic-search knobs without network probes; server backends degrade to hash.
pub fn offline_semantic_env(rerank: Option<bool>) -> SemanticEnv {
    let name = backend_name();
    let backend = match name.as_str() {
        "native" => native_resolution().0,
        _ => EffectiveBackend::Hash,
    };
    build_semantic_env(&name, backend, None, rerank)
}

fn build_semantic_env(
    name: &str,
    backend: EffectiveBackend,
    server_base_url: Option<String>,
    rerank: Option<bool>,
) -> SemanticEnv {
    let model = match backend {
        EffectiveBackend::Server => server_model_stamp(name).unwrap_or_default(),
        EffectiveBackend::Native => NATIVE_MODEL.to_string(),
        EffectiveBackend::Hash => HASH_MODEL.to_string(),
        EffectiveBackend::Unavailable => String::new(),
    };
    let native_cold = name == "native" && backend == EffectiveBackend::Hash;
    let hash_fallback = native_cold
        || (backend == EffectiveBackend::Hash
            && matches!(name, "local" | "server" | "omlx" | "ollama"));
    let reranker_available = reranker_available();
    let rerank_on = match rerank {
        Some(false) => false,
        Some(true) => reranker_available,
        None => rerank_enabled(),
    };
    SemanticEnv {
        fusion_enabled: fusion_enabled(),
        backend,
        hash_fallback,
        native_cold,
        model,
        rerank_on,
        rerank_override: rerank,
        reranker_available,
        ann_enabled: ann_backend_enabled(),
        min_margin: rerank_min_margin(),
        server_base_url,
        server_api_key: config_value("CAIRN_EMBED_API_KEY"),
    }
}

// --- hash embedder -----------------------------------------------------------

/// Deterministic unit-norm hash vector for text.
pub fn hash_vec(text: &str) -> Vec<f64> {
    let mut vec = vec![0.0f64; DEFAULT_DIM];
    let mut seen: HashSet<String> = HashSet::new();
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut flush = |current: &mut String| {
        if !current.is_empty() && seen.insert(current.clone()) {
            tokens.push(std::mem::take(current));
        } else {
            current.clear();
        }
    };
    for ch in text.to_lowercase().chars() {
        if ch.is_alphanumeric() {
            current.push(ch);
        } else {
            flush(&mut current);
        }
    }
    flush(&mut current);
    for token in &tokens {
        let digest = Sha256::digest(token.as_bytes());
        let idx = (u32::from_le_bytes([digest[0], digest[1], digest[2], digest[3]])
            % DEFAULT_DIM as u32) as usize;
        let sign = if digest[4] & 1 == 0 { 1.0 } else { -1.0 };
        let mag = (u32::from_le_bytes([digest[5], digest[6], digest[7], digest[8]]) % 1000) as f64
            / 1000.0;
        vec[idx] += sign * (0.5 + mag);
    }
    let norm = vec.iter().map(|v| v * v).sum::<f64>().sqrt();
    if norm > 0.0 {
        for v in &mut vec {
            *v /= norm;
        }
    }
    vec
}

/// Float sequence to float32 little-endian BLOB.
pub fn floats_to_blob(floats: &[f32]) -> Vec<u8> {
    let mut blob = Vec::with_capacity(floats.len() * 4);
    for f in floats {
        blob.extend_from_slice(&f.to_le_bytes());
    }
    blob
}

// --- OpenAI-compatible embeddings-server transport ---------------------------

fn embed_timeout() -> Result<Duration, String> {
    const DEFAULT_S: f64 = 30.0;
    match config_value("CAIRN_EMBED_TIMEOUT") {
        None => Ok(Duration::from_secs_f64(DEFAULT_S)),
        Some(raw) => match raw.parse::<f64>() {
            Ok(v) if v.is_finite() && v > 0.0 => Ok(Duration::from_secs_f64(v)),
            _ => Err(format!("invalid CAIRN_EMBED_TIMEOUT: {raw}")),
        },
    }
}

/// True for loopback targets: 127.0.0.0/8, ::1, and the `localhost` name.
fn is_loopback_host(host: &str) -> bool {
    let bare = host.trim_matches(['[', ']']);
    if bare.eq_ignore_ascii_case("localhost") {
        return true;
    }
    bare.parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_loopback())
}

/// Refuse cleartext http off the loopback unless opted in: the bearer key and
/// the embedded corpus would travel unencrypted.
fn ensure_loopback_http(scheme: &str, host: &str) -> Result<(), String> {
    if scheme.eq_ignore_ascii_case("http")
        && !is_loopback_host(host)
        && env::var("CAIRN_EMBED_ALLOW_REMOTE_HTTP").ok().as_deref() != Some("1")
    {
        return Err(format!(
            "refusing cleartext http to non-loopback host '{host}': the API key and \
             indexed text would travel unencrypted; set CAIRN_EMBED_ALLOW_REMOTE_HTTP=1 \
             to allow it"
        ));
    }
    Ok(())
}

/// Parse an absolute http URL into (host, port, path), rejecting other schemes,
/// bad ports, userinfo/query/fragment, and cleartext to non-loopback hosts
/// unless `CAIRN_EMBED_ALLOW_REMOTE_HTTP=1`.
pub fn parse_http_url(url: &str) -> Result<(String, u16, String), String> {
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| format!("not an absolute http URL: {url}"))?;
    if !scheme.eq_ignore_ascii_case("http") {
        return Err(format!(
            "unsupported URL scheme '{scheme}': the embedding-server transport \
             speaks plain http (loopback servers)"
        ));
    }
    if rest.contains(['?', '#', '@']) {
        return Err(format!(
            "URL carries userinfo, query, or fragment; only a host, port, and \
             path are supported: {url}"
        ));
    }
    let (authority, path) = match rest.split_once('/') {
        Some((authority, path)) => (authority, format!("/{path}")),
        None => (rest, String::from("/")),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (
            host.to_string(),
            port.parse::<u16>()
                .map_err(|_| format!("bad port in {url}"))?,
        ),
        None => (authority.to_string(), 80),
    };
    ensure_loopback_http(scheme, &host)?;
    Ok((host, port, path))
}

fn http_request(
    method: &str,
    base: &str,
    path_suffix: &str,
    body: Option<&str>,
    api_key: Option<&str>,
    timeout: Duration,
) -> Result<HttpReply, String> {
    let url = format!(
        "{}/{}",
        base.trim_end_matches('/'),
        path_suffix.trim_start_matches('/')
    );
    let (host, port, path) = parse_http_url(&url)?;
    let auth = api_key.map(|key| format!("Authorization: Bearer {key}"));
    let headers: Vec<&str> = auth.iter().map(String::as_str).collect();
    http::request(&host, port, method, &path, body, &headers, timeout)
}

fn probe_server(base: &str, model: &str, api_key: Option<&str>) -> bool {
    let Ok(reply) = http_request(
        "GET",
        base,
        "/models",
        None,
        api_key,
        Duration::from_secs(2),
    ) else {
        return false;
    };
    if reply.status != 200 {
        return false;
    }
    let Ok(listing) = serde_json::from_slice::<serde_json::Value>(&reply.body) else {
        return false;
    };
    listing
        .get("data")
        .and_then(|d| d.as_array())
        .map(|entries| {
            entries
                .iter()
                .any(|e| e.get("id").and_then(|id| id.as_str()) == Some(model))
        })
        .unwrap_or(false)
}

fn malformed_error(body: &[u8]) -> String {
    format!(
        "embedding server returned malformed response: {}",
        String::from_utf8_lossy(&body[..body.len().min(120)])
    )
}

/// Embed texts through the configured server with bounded retries and validation.
pub fn server_embed(
    texts: &[String],
    base: &str,
    model: &str,
    api_key: Option<&str>,
) -> Result<(Vec<Vec<u8>>, usize), String> {
    if texts.is_empty() {
        return Ok((Vec::new(), 0));
    }
    let timeout = embed_timeout()?;
    let batch: usize = match config_value("CAIRN_EMBED_SERVER_BATCH") {
        None => 32,
        Some(raw) => match raw.parse::<usize>() {
            Ok(b) if b >= 1 => b,
            _ => return Err(format!("invalid CAIRN_EMBED_SERVER_BATCH: {raw}")),
        },
    };
    let mut blobs: Vec<Vec<u8>> = Vec::with_capacity(texts.len());
    let mut dim = 0;
    for chunk in texts.chunks(batch) {
        let payload = serde_json::json!({ "model": model, "input": chunk }).to_string();
        let mut raw: Option<Vec<u8>> = None;
        let mut last_error = String::new();
        for attempt in 0..=3 {
            match http_request(
                "POST",
                base,
                "/embeddings",
                Some(&payload),
                api_key,
                timeout,
            ) {
                Ok(reply) => {
                    if reply.status == 429 || reply.status >= 500 {
                        last_error = format!(
                            "HTTP {}: {}",
                            reply.status,
                            String::from_utf8_lossy(&reply.body)
                        );
                    } else if reply.status >= 400 {
                        let detail = String::from_utf8_lossy(&reply.body);
                        let message = serde_json::from_str::<serde_json::Value>(&detail)
                            .ok()
                            .and_then(|v| {
                                v.get("error")?.get("message")?.as_str().map(String::from)
                            })
                            .unwrap_or_else(|| detail.to_string());
                        return Err(format!(
                            "embedding server rejected the request (HTTP {}): {}",
                            reply.status, message
                        ));
                    } else if (300..400).contains(&reply.status) {
                        return Err(format!(
                            "embedding server returned redirect (HTTP {}); redirects are not followed",
                            reply.status
                        ));
                    } else if !(200..300).contains(&reply.status) {
                        return Err(format!(
                            "embedding server returned unexpected status (HTTP {})",
                            reply.status
                        ));
                    } else {
                        raw = Some(reply.body);
                        break;
                    }
                }
                Err(e) => last_error = e,
            }
            if attempt < 3 {
                std::thread::sleep(Duration::from_secs_f64(0.5 * 2f64.powi(attempt)));
            }
        }
        let Some(raw) = raw else {
            return Err(format!(
                "embedding server unreachable after 3 retries: {last_error}"
            ));
        };
        let parsed: serde_json::Value =
            serde_json::from_slice(&raw).map_err(|_| malformed_error(&raw))?;
        let mut entries: Vec<(i64, Vec<f32>)> = parsed
            .get("data")
            .and_then(|d| d.as_array())
            .ok_or_else(|| malformed_error(&raw))?
            .iter()
            .filter_map(|entry| {
                let index = entry.get("index")?.as_i64()?;
                let embedding = entry.get("embedding")?.as_array()?;
                let vec: Vec<f32> = embedding
                    .iter()
                    .map(|v| v.as_f64().map(|f| f as f32))
                    .collect::<Option<Vec<_>>>()?;
                Some((index, vec))
            })
            .collect();
        if entries.len() != chunk.len() {
            return Err(format!(
                "embedding server returned {} vectors for {} inputs",
                entries.len(),
                chunk.len()
            ));
        }
        entries.sort_by_key(|(index, _)| *index);
        for (_, vec) in entries {
            if dim == 0 {
                dim = vec.len();
            } else if vec.len() != dim {
                return Err(format!(
                    "mixed-dimension batch: expected {dim}-dim vectors, got {}",
                    vec.len()
                ));
            }
            blobs.push(floats_to_blob(&vec));
        }
    }
    Ok((blobs, dim))
}

/// Embed one natural-language query with the active backend.
pub fn embed_query(env: &SemanticEnv, text: &str) -> Result<(Vec<u8>, usize), String> {
    match env.backend {
        EffectiveBackend::Hash => {
            let vec = hash_vec(text);
            let dim = vec.len();
            let floats: Vec<f32> = vec.iter().map(|v| *v as f32).collect();
            Ok((floats_to_blob(&floats), dim))
        }
        EffectiveBackend::Server => {
            let base = env
                .server_base_url
                .as_deref()
                .ok_or_else(|| "server backend resolved without a base URL".to_string())?;
            server_embed(
                &[text.to_string()],
                base,
                &server_model(),
                env.server_api_key.as_deref(),
            )
            .map(|(mut blobs, dim)| (blobs.remove(0), dim))
        }
        EffectiveBackend::Native => {
            let (blobs, dim) = native_embed_texts(&[text.to_string()], 1)?;
            Ok((blobs[0].clone(), dim))
        }
        EffectiveBackend::Unavailable => Err("embedding backend unavailable".to_string()),
    }
}

/// Whether this binary carries the in-process bge-m3 backend.
pub fn native_feature_enabled() -> bool {
    cfg!(feature = "local-embed")
}

/// Error naming the missing cargo feature for native-backend requests.
pub fn native_feature_hint() -> String {
    "CAIRN_EMBED_BACKEND=native embeds in-process but requires a build \
     with the local-embed cargo feature: \
     cargo install --git https://github.com/tanlnm512/cairn --features local-embed cairn-cli"
        .to_string()
}

/// Whether the native model cache is warm; false when the feature is off.
pub fn native_model_cached() -> bool {
    #[cfg(feature = "local-embed")]
    {
        crate::embed_native::model_cached()
    }
    #[cfg(not(feature = "local-embed"))]
    {
        false
    }
}

/// Corpus/query-leg transport into the gated embedder; returns `(blobs, dim)`
/// under the one native stamp.
pub fn native_embed_texts(
    texts: &[String],
    batch_size: usize,
) -> Result<(Vec<Vec<u8>>, usize), String> {
    #[cfg(feature = "local-embed")]
    {
        let vectors = crate::embed_native::embed(texts, batch_size)?;
        let dim = vectors.first().map(Vec::len).unwrap_or(0);
        if dim == 0 {
            return Err("native backend returned empty embeddings".to_string());
        }
        let mut blobs = Vec::with_capacity(vectors.len());
        for vec in &vectors {
            if vec.len() != dim {
                return Err(format!(
                    "mixed-dimension batch: expected {dim}-dim vectors, got {}",
                    vec.len()
                ));
            }
            blobs.push(floats_to_blob(vec));
        }
        Ok((blobs, dim))
    }
    #[cfg(not(feature = "local-embed"))]
    {
        let _ = (texts, batch_size);
        Err(native_feature_hint())
    }
}

/// Download the native model weights without embedding (pre-warm).
pub fn native_warm_model() -> Result<(), String> {
    #[cfg(feature = "local-embed")]
    {
        crate::embed_native::warm_model()
    }
    #[cfg(not(feature = "local-embed"))]
    {
        Err(native_feature_hint())
    }
}

/// Shown when the configured backend cannot serve.
pub fn install_hint() -> String {
    "No embedding backend is serving real vectors. \
     Set CAIRN_EMBED_BACKEND=omlx or ollama (or server + \
     CAIRN_EMBED_BASE_URL) to use a local OpenAI-compatible embeddings \
     server -- no model install needed. \
     Or set CAIRN_EMBED_BACKEND=hash for a dep-free smoke test. \
     For in-process embedding set CAIRN_EMBED_BACKEND=native with a \
     local-embed feature build (cargo install --features local-embed)."
        .to_string()
}

#[cfg(test)]
mod tests;
