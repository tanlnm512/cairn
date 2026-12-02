//! Search-family tool semantics.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;
use std::time::{Duration, Instant};

#[cfg(feature = "local-embed")]
use super::semantic_env;
use super::{
    EffectiveBackend, HASH_MODEL, NATIVE_MODEL, SemanticEnv, SemanticMatch, cosine_scan,
    embed_query, exact_name_hit, floats_to_blob, fused_margin, hash_vec, install_hint,
    is_fts_prefix_pattern, netloc_of, pattern_to_fts, render_search_symbols,
    render_semantic_search, resolve_backend, round4, rrf_fuse, semantic_search, server_model,
    take_dense_error,
};

fn env_hash() -> SemanticEnv {
    SemanticEnv {
        fusion_enabled: true,
        backend: EffectiveBackend::Hash,
        hash_fallback: false,
        native_cold: false,
        model: HASH_MODEL.to_string(),
        rerank_on: false,
        rerank_override: None,
        reranker_available: false,
        ann_enabled: true,
        min_margin: 0.45,
        server_base_url: None,
        server_api_key: None,
    }
}

fn f64_close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

fn canned_reply(body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

// --- FTS pattern conversion --------------------------------------------------

#[test]
fn fts_pattern_routing_selects_the_conversion_path() {
    // (pattern, pattern_to_fts, is_fts_prefix_pattern where pinned)
    let rows: [(&str, Option<&str>, Option<bool>); 6] = [
        ("Acti*", Some("Acti*"), Some(true)),
        ("_render_active", Some("\"render active\"*"), Some(false)),
        ("", None, None),
        ("  ", None, None),
        ("***", None, None),
        // The FTS tokenizer splits on ASCII-only classes, so é breaks the token.
        ("café", Some("\"caf\"*"), None),
    ];
    for (pattern, fts, prefix) in rows {
        assert_eq!(
            pattern_to_fts(pattern).as_deref(),
            fts,
            "conversion for {pattern:?}"
        );
        if let Some(prefix) = prefix {
            assert_eq!(
                is_fts_prefix_pattern(pattern),
                prefix,
                "prefix flag for {pattern:?}"
            );
        }
    }
}

// --- hash embedder -----------------------------------------------------------

#[test]
fn hash_vector_matches_the_reference() {
    // Golden values: hash vectors persist in stores, so the output must stay byte-stable.
    let vec = hash_vec("hello world");
    assert_eq!(vec.len(), 256);
    let nonzero: Vec<(usize, f64)> = vec
        .iter()
        .enumerate()
        .filter(|(_, v)| **v != 0.0)
        .map(|(i, v)| (i, *v))
        .collect();
    assert_eq!(nonzero.len(), 2);
    assert_eq!(nonzero[0].0, 44);
    assert!(
        f64_close(nonzero[0].1, -0.6698596209144062),
        "{:?}",
        nonzero[0]
    );
    assert_eq!(nonzero[1].0, 72);
    assert!(
        f64_close(nonzero[1].1, 0.7424877697769897),
        "{:?}",
        nonzero[1]
    );
}

#[test]
fn single_token_hash_vector_is_unit_norm_at_its_dimension() {
    // sha256("build") derives idx=68, sign=+, magnitude contribution 1.057.
    let vec = hash_vec("build");
    let nonzero: Vec<(usize, f64)> = vec
        .iter()
        .enumerate()
        .filter(|(_, v)| **v != 0.0)
        .map(|(i, v)| (i, *v))
        .collect();
    assert_eq!(nonzero, vec![(68, 1.0)]);
}

#[test]
fn blob_encoding_is_little_endian_f32() {
    let blob = floats_to_blob(&[1.0, -0.5]);
    assert_eq!(blob, vec![0, 0, 0x80, 0x3f, 0, 0, 0, 0xbf]);
}

// --- cosine scan -------------------------------------------------------------

#[test]
fn cosine_scan_skips_malformed_and_zero_rows() {
    let q = floats_to_blob(&[1.0, 0.0]);
    let good = floats_to_blob(&[1.0, 0.0]);
    let wrong_dim = floats_to_blob(&[1.0, 0.0, 0.0]);
    let truncated = vec![0u8; 5];
    let zero = floats_to_blob(&[0.0, 0.0]);
    let rows = vec![(wrong_dim, 3), (truncated, 2), (zero, 2), (good, 2)];
    let scored = cosine_scan(&q, 2, &rows, 0.0);
    assert_eq!(scored.len(), 1);
    assert_eq!(scored[0].1, 3);
    assert!(f64_close(scored[0].0, 1.0));
}

#[test]
fn cosine_scan_threshold_and_stable_ties() {
    let q = floats_to_blob(&[1.0, 0.0]);
    let a = floats_to_blob(&[0.5, 0.5]);
    let b = floats_to_blob(&[0.5, 0.5]);
    let c = floats_to_blob(&[0.1, 0.9]);
    let rows = vec![(a, 2), (b, 2), (c, 2)];
    let scored = cosine_scan(&q, 2, &rows, 0.4);
    assert_eq!(
        scored.iter().map(|(_, i)| *i).collect::<Vec<_>>(),
        vec![0, 1]
    );
    assert!(f64_close(scored[0].0, scored[1].0));
}

// --- RRF fusion --------------------------------------------------------------

#[test]
fn rrf_matches_the_reference_values() {
    let fused = rrf_fuse(
        &[
            vec!["a".into(), "b".into(), "c".into()],
            vec!["b".into(), "d".into()],
        ],
        60,
    );
    let expected = [
        ("b", 0.03252247488101534),
        ("a", 0.01639344262295082),
        ("d", 0.016129032258064516),
        ("c", 0.015873015873015872),
    ];
    assert_eq!(fused.len(), expected.len());
    for ((id, score), (want_id, want_score)) in fused.iter().zip(expected.iter()) {
        assert_eq!(id, want_id);
        assert!(f64_close(*score, *want_score), "{score} != {want_score}");
    }
}

#[test]
fn rrf_tie_breaks_by_doc_id() {
    let fused = rrf_fuse(&[vec!["z".into()], vec!["a".into()]], 60);
    assert_eq!(fused[0].0, "a");
    assert_eq!(fused[1].0, "z");
}

#[test]
fn round4_truncates_like_round_half_even() {
    assert!(f64_close(round4(0.01639344262295082), 0.0164));
    assert!(f64_close(round4(0.03252247488101534), 0.0325));
}

// --- rerank availability gate ------------------------------------------------

#[test]
fn margin_gate_scores_the_decisive_top_to_edge_gap() {
    let candidates = vec![
        match_at("a", "fused(bm25+semantic)", 0.032),
        match_at("b", "semantic", 0.016),
    ];
    assert!(f64_close(fused_margin(&candidates, 10), 0.5));
    let sparse = vec![match_at("a", "semantic", 0.02)];
    assert!(f64_close(fused_margin(&sparse, 10), 1.0));
    assert!(f64_close(fused_margin(&[], 10), 1.0));
}

#[test]
fn exact_name_hit_matches_name_and_qualified_tail() {
    let top = match_at("target_is_last", "semantic", 0.02);
    assert!(exact_name_hit("target_is_last", &top));
    assert!(!exact_name_hit("other", &top));
    let mut qualified = match_at("target_is_last", "semantic", 0.02);
    qualified.qualified_name = Some("Class.target_is_last".into());
    assert!(exact_name_hit("Class.target_is_last", &qualified));
    assert!(exact_name_hit("target_is_last", &qualified));
}

// --- rendering ---------------------------------------------------------------

#[test]
fn search_render_truncates_past_fifty() {
    use super::SymbolRow;
    let rows: Vec<SymbolRow> = (0..60)
        .map(|i| SymbolRow {
            id: format!("s{i}"),
            kind: "function".into(),
            name: format!("sym{i}"),
            qualified_name: None,
            file_path: "src/a.py".into(),
            line_start: Some(i),
            repo: "cairn".into(),
        })
        .collect();
    let text = render_search_symbols("sym*", &rows);
    assert!(text.starts_with("60 symbols matching 'sym*':"));
    assert!(text.contains("  ... and 10 more"));
    assert_eq!(text.matches("\n  function").count(), 50);
}

#[test]
fn search_render_shows_none_for_missing_line() {
    use super::SymbolRow;
    let rows = vec![SymbolRow {
        id: "s".into(),
        kind: "module".into(),
        name: "m".into(),
        qualified_name: None,
        file_path: "a.py".into(),
        line_start: None,
        repo: "r".into(),
    }];
    assert!(render_search_symbols("m", &rows).contains("a.py:None  (r)"));
}

#[test]
fn semantic_render_labels_provenance_and_chunk() {
    let mut row = match_at("x", "fused(bm25+semantic)", 0.03252247488101534);
    row.chunk = "File: a/b.py\nBody: x".into();
    let text = render_semantic_search("q", &[row], true);
    assert!(text.starts_with("=== semantic_search: \"q\" (1 match(es)) ==="));
    assert!(text.contains("  [fused(bm25+semantic) 0.03] function x  (b.py)  [cairn]"));
    assert!(text.contains("\n    File: a/b.py"));
    assert!(text.ends_with(
        "Note: these are similarity-scored fuzzy matches, not structural edges. \
         Use get_callers/impact_analysis to verify precise relationships."
    ));
}

#[test]
fn semantic_render_empty_message_tracks_fusion() {
    let off = render_semantic_search("q", &[], false);
    assert!(off.contains("found anything above the cosine threshold."));
    let on = render_semantic_search("q", &[], true);
    assert!(on.contains("found anything. The corpus"));
    assert!(!on.contains("above the cosine threshold"));
}

fn match_at(id: &str, provenance: &str, score: f64) -> SemanticMatch {
    SemanticMatch {
        id: id.into(),
        kind: "function".into(),
        name: id.into(),
        qualified_name: None,
        file_path: "a/b.py".into(),
        repo: "cairn".into(),
        score,
        provenance: provenance.into(),
        reranked: false,
        chunk: String::new(),
    }
}

// --- knobs and transports ----------------------------------------------------

#[test]
fn vec_table_sanitizes_model_stamps() {
    let table =
        |m: &str| cairn_store::vec0::table_name(m, cairn_store::vec0::VecSource::Embeddings);
    assert_eq!(table("hash-256-v1"), "vec_hash_256_v1");
    assert_eq!(
        table("server/127.0.0.1:8000/bge-m3"),
        "vec_server_127_0_0_1_8000_bge_m3"
    );
    assert_eq!(table(NATIVE_MODEL), "vec_native_BAAI_bge_m3");
}

#[test]
fn netloc_strips_ipv6_brackets() {
    assert_eq!(netloc_of("http://127.0.0.1:8000/v1"), "127.0.0.1:8000");
    assert_eq!(netloc_of("http://[::1]:8000/v1"), "::1:8000");
}

#[test]
fn unknown_backend_names_resolve_to_local_semantics() {
    let (backend, base) = resolve_backend("hash");
    assert_eq!(backend, EffectiveBackend::Hash);
    assert!(base.is_none());
    let (backend, base) = resolve_backend("not-a-backend");
    assert_eq!(backend, EffectiveBackend::Hash);
    assert!(base.is_none());
    // Feature-off builds reject the name instead of silently hashing.
    #[cfg(not(feature = "local-embed"))]
    {
        let (backend, base) = resolve_backend("native");
        assert_eq!(backend, EffectiveBackend::Unavailable);
        assert!(base.is_none());
    }
}

// --- native backend resolution --------------------------------------------------

/// Env-mutating native tests serialize here; values restore after the body.
#[cfg(feature = "local-embed")]
fn with_embed_env(backend: &str, cache_root: &std::path::Path, body: impl FnOnce()) {
    let _guard = crate::EMBED_ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let keys = ["CAIRN_EMBED_BACKEND", "FASTEMBED_CACHE_DIR", "HF_HOME"];
    let saved: Vec<(&str, Option<String>)> = keys
        .iter()
        .map(|key| (*key, std::env::var(key).ok()))
        .collect();
    unsafe {
        std::env::set_var("CAIRN_EMBED_BACKEND", backend);
        std::env::set_var("FASTEMBED_CACHE_DIR", cache_root);
        std::env::remove_var("HF_HOME");
    }
    body();
    unsafe {
        for (key, value) in saved {
            match value {
                Some(previous) => std::env::set_var(key, previous),
                None => std::env::remove_var(key),
            }
        }
    }
}

#[cfg(feature = "local-embed")]
fn unique_temp_dir(tag: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "cairn-native-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ))
}

#[cfg(feature = "local-embed")]
#[test]
fn native_cold_cache_falls_back_to_hash_with_marker() {
    let dir = unique_temp_dir("cold");
    with_embed_env("native", &dir, || {
        let env = semantic_env(None);
        assert_eq!(env.backend, EffectiveBackend::Hash);
        assert!(env.hash_fallback);
        assert!(env.native_cold);
        assert_eq!(env.model, HASH_MODEL);
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(feature = "local-embed")]
#[test]
fn native_warm_cache_resolves_native_stamp() {
    let dir = unique_temp_dir("warm");
    let commit = "0123456789abcdef";
    let repo = dir.join("models--BAAI--bge-m3");
    std::fs::create_dir_all(repo.join("refs")).expect("refs dir");
    std::fs::write(repo.join("refs").join("main"), commit).expect("ref");
    let onnx = repo.join("snapshots").join(commit).join("onnx");
    std::fs::create_dir_all(&onnx).expect("snapshot dir");
    std::fs::write(onnx.join("model.onnx"), b"x").expect("model");
    std::fs::write(onnx.join("model.onnx_data"), b"x").expect("weights");
    with_embed_env("native", &dir, || {
        let (backend, base) = resolve_backend("native");
        assert_eq!(backend, EffectiveBackend::Native);
        assert!(base.is_none());
        let env = semantic_env(None);
        assert_eq!(env.backend, EffectiveBackend::Native);
        assert!(!env.hash_fallback);
        assert!(!env.native_cold);
        assert_eq!(env.model, NATIVE_MODEL);
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn install_hint_names_only_shipped_backends() {
    let hint = install_hint();
    assert!(!hint.contains("[semantic]"), "{hint}");
    assert!(hint.contains("CAIRN_EMBED_BACKEND=omlx"), "{hint}");
    assert!(hint.contains("CAIRN_EMBED_BASE_URL"), "{hint}");
    assert!(hint.contains("CAIRN_EMBED_BACKEND=hash"), "{hint}");
    assert!(hint.contains("local-embed"), "{hint}");
}

#[test]
fn embed_query_hash_is_deterministic() {
    let env = env_hash();
    let (blob_a, dim_a) = embed_query(&env, "hello world").expect("hash embed");
    let (blob_b, dim_b) = embed_query(&env, "hello world").expect("hash embed");
    assert_eq!((dim_a, dim_b), (256, 256));
    assert_eq!(blob_a, blob_b);
    assert_eq!(blob_a.len(), 256 * 4);
}

// --- http transport policy ---------------------------------------------------

#[test]
fn cleartext_http_off_loopback_requires_opt_in() {
    let err = super::parse_http_url("http://gpu.internal:8000/v1").expect_err("remote cleartext");
    assert!(err.contains("gpu.internal"), "{err}");
    assert!(err.contains("CAIRN_EMBED_ALLOW_REMOTE_HTTP=1"), "{err}");
    let saved = std::env::var("CAIRN_EMBED_ALLOW_REMOTE_HTTP").ok();
    // SAFETY: no other test reads this var; restored before returning.
    unsafe { std::env::set_var("CAIRN_EMBED_ALLOW_REMOTE_HTTP", "1") };
    assert_eq!(
        super::parse_http_url("http://gpu.internal:8000/v1"),
        Ok(("gpu.internal".into(), 8000, "/v1".into()))
    );
    match saved {
        // SAFETY: restoring the saved value.
        Some(v) => unsafe { std::env::set_var("CAIRN_EMBED_ALLOW_REMOTE_HTTP", v) },
        None => unsafe { std::env::remove_var("CAIRN_EMBED_ALLOW_REMOTE_HTTP") },
    }
    // Loopback http never needs the opt-in; https keeps its unsupported-scheme error.
    for base in ["127.0.0.1", "[::1]", "localhost"] {
        assert_eq!(
            super::parse_http_url(&format!("http://{base}:8000/v1")),
            Ok((base.to_string(), 8000, "/v1".into())),
            "loopback host {base}"
        );
    }
    let err = super::parse_http_url("https://gpu.internal:8000/v1").expect_err("https");
    assert!(err.contains("unsupported URL scheme 'https'"), "{err}");
}

#[test]
fn server_base_url_validates_the_configured_transport() {
    let saved_base = std::env::var("CAIRN_EMBED_BASE_URL").ok();
    let saved_opt = std::env::var("CAIRN_EMBED_ALLOW_REMOTE_HTTP").ok();
    // SAFETY: these vars are private to this test; restored before returning.
    unsafe { std::env::set_var("CAIRN_EMBED_BASE_URL", "http://gpu.internal:8000/v1") };
    let err = super::server_base_url("server").expect_err("remote cleartext base");
    assert!(err.contains("CAIRN_EMBED_ALLOW_REMOTE_HTTP=1"), "{err}");
    unsafe { std::env::set_var("CAIRN_EMBED_ALLOW_REMOTE_HTTP", "1") };
    assert_eq!(
        super::server_base_url("server"),
        Ok("http://gpu.internal:8000/v1".to_string())
    );
    unsafe {
        std::env::set_var("CAIRN_EMBED_BASE_URL", "http://127.0.0.1:8000/v1");
        std::env::remove_var("CAIRN_EMBED_ALLOW_REMOTE_HTTP");
    }
    assert_eq!(
        super::server_base_url("server"),
        Ok("http://127.0.0.1:8000/v1".to_string())
    );
    unsafe {
        match saved_base {
            Some(v) => std::env::set_var("CAIRN_EMBED_BASE_URL", v),
            None => std::env::remove_var("CAIRN_EMBED_BASE_URL"),
        }
        match saved_opt {
            Some(v) => std::env::set_var("CAIRN_EMBED_ALLOW_REMOTE_HTTP", v),
            None => std::env::remove_var("CAIRN_EMBED_ALLOW_REMOTE_HTTP"),
        }
    }
}

fn serve_once(response: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            drain_request(&mut stream);
            let _ = stream.write_all(response.as_bytes());
        }
    });
    format!("http://{addr}")
}

/// Read one full request (headers + content-length body) before replying.
fn drain_request(stream: &mut std::net::TcpStream) {
    let mut raw: Vec<u8> = Vec::new();
    let mut buf = [0u8; 4096];
    let header_end = loop {
        if let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break end;
        }
        let n = stream.read(&mut buf).unwrap_or(0);
        if n == 0 {
            return;
        }
        raw.extend_from_slice(&buf[..n]);
    };
    let head = String::from_utf8_lossy(&raw[..header_end]).to_string();
    let length = head
        .lines()
        .find_map(|l| {
            let (name, value) = l.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())?
        })
        .unwrap_or(0);
    let total = header_end + 4 + length;
    while raw.len() < total {
        let n = stream.read(&mut buf).unwrap_or(0);
        if n == 0 {
            return;
        }
        raw.extend_from_slice(&buf[..n.min(total - raw.len())]);
    }
}

#[test]
fn probe_accepts_matching_model_and_rejects_missing() {
    let base = serve_once(canned_reply("{\"data\":[{\"id\":\"bge-m3\"}]}"));
    assert!(super::probe_server(&base, "bge-m3", None));
    assert!(!super::probe_server(&base, "other-model", None));
    assert!(!super::probe_server("http://127.0.0.1:1", "bge-m3", None));
}

#[test]
fn server_embed_parses_indexed_vectors() {
    let addr = serve_once(canned_reply(
        "{\"data\":[{\"index\":1,\"embedding\":[0.0,1.0]},{\"index\":0,\"embedding\":[1.0,0.0]}]}",
    ));
    let (blobs, dim) = super::server_embed(&["a".into(), "b".into()], &addr, "bge-m3", None)
        .expect("server embed");
    assert_eq!(dim, 2);
    assert_eq!(blobs.len(), 2);
    // Index order restored: input[0] carries embedding index 0.
    assert_eq!(floats_to_blob(&[1.0, 0.0]), blobs[0]);
    assert_eq!(floats_to_blob(&[0.0, 1.0]), blobs[1]);
}

#[test]
fn server_embed_surfaces_rejections_without_retrying_4xx() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            drain_request(&mut stream);
            let body = "{\"error\":{\"message\":\"model not found\"}}";
            let reply = format!(
                "HTTP/1.1 404 Not Found\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    let err = super::server_embed(&["a".into()], &format!("http://{addr}"), "nope", None)
        .expect_err("rejected");
    assert!(err.contains("HTTP 404"), "{err}");
    assert!(err.contains("model not found"), "{err}");
}

#[test]
fn embed_query_sends_the_transport_model_id_not_the_stamp() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    let seen = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let log = std::sync::Arc::clone(&seen);
    thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let mut raw = Vec::new();
        let mut buf = [0u8; 2048];
        loop {
            let Ok(n) = stream.read(&mut buf) else {
                return;
            };
            raw.extend_from_slice(&buf[..n]);
            let complete = raw
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
                .is_some_and(|end| {
                    let head = String::from_utf8_lossy(&raw[..end]).to_string();
                    let length = head
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())?
                        })
                        .unwrap_or(0);
                    raw.len() >= end + 4 + length
                });
            if complete {
                break;
            }
        }
        *log.lock().expect("log") = String::from_utf8_lossy(&raw).to_string();
        let _ = stream.write_all(
            canned_reply("{\"data\":[{\"index\":0,\"embedding\":[1.0,0.0]}]}").as_bytes(),
        );
    });
    let env = SemanticEnv {
        backend: EffectiveBackend::Server,
        model: "server/127.0.0.1:8000/row-stamp".to_string(),
        server_base_url: Some(format!("http://{addr}")),
        server_api_key: None,
        ..env_hash()
    };

    let (blob, dim) = embed_query(&env, "find the closure builder").expect("server embed");

    assert_eq!((dim, blob.len()), (2, 8));
    let expected = server_model();
    assert_ne!(expected, env.model);
    let request = seen.lock().expect("log").clone();
    assert!(
        request.contains(&format!("\"model\":\"{expected}\"")),
        "{request}"
    );
}

#[test]
fn failed_dense_query_is_reported_in_the_rendered_search() {
    let body = "{\"error\":{\"message\":\"model not found\"}}";
    let base = serve_once(format!(
        "HTTP/1.1 404 Not Found\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    ));
    let env = SemanticEnv {
        backend: EffectiveBackend::Server,
        model: "server/127.0.0.1:8000/row-stamp".to_string(),
        server_base_url: Some(base),
        server_api_key: None,
        fusion_enabled: false,
        ..env_hash()
    };
    let dir = std::env::temp_dir().join(format!(
        "cairn-dense-error-{}-{}",
        std::process::id(),
        Instant::now().elapsed().as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("dir");
    let conn = cairn_store::schema::open_initialized(&dir.join("store.kg")).expect("store");

    let rows = semantic_search(&conn, "anything", 5, 0.3, &env);

    drop(conn);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(rows.is_empty());
    let text = render_semantic_search("anything", &rows, false);
    assert!(text.contains("Vector scan skipped: "), "{text}");
    assert!(text.contains("model not found"), "{text}");
    assert_eq!(take_dense_error(), None);
    let clean = render_semantic_search("anything", &[], false);
    assert!(!clean.contains("Vector scan skipped"), "{clean}");
}

#[test]
fn unreachable_server_fails_after_bounded_retries() {
    let started = Instant::now();
    let err = super::server_embed(&["a".into()], "http://127.0.0.1:1", "m", None)
        .expect_err("unreachable");
    assert!(err.contains("unreachable after 3 retries"), "{err}");
    // Backoff schedule 0.5 + 1.0 + 2.0 elapses between the four attempts.
    assert!(started.elapsed() >= Duration::from_secs_f64(3.4));
}

// --- rerank stage ---------------------------------------------------------

fn rerank_candidate(id: &str, chunk: &str) -> super::SemanticMatch {
    super::SemanticMatch {
        id: id.into(),
        kind: "function".into(),
        name: id.into(),
        qualified_name: Some(id.into()),
        file_path: format!("src/{id}.rs"),
        repo: "cairn".into(),
        score: 0.01,
        provenance: "fused".into(),
        reranked: false,
        chunk: chunk.into(),
    }
}

#[test]
fn apply_rerank_scores_reorders_prunes_and_marks() {
    let candidates = vec![
        rerank_candidate("a", ""),
        rerank_candidate("b", ""),
        rerank_candidate("c", ""),
    ];
    // c wins, b sits inside the margin, a falls outside it.
    let out = super::apply_rerank_scores(candidates, &[0.1, 0.6, 0.95], 0.45);
    let ids: Vec<&str> = out.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, vec!["c", "b"], "desc order with tail pruned");
    assert!(out.iter().all(|m| m.reranked && m.provenance == "rerank"));
    assert!((out[0].score - 0.95).abs() < 1e-9);
}

#[test]
fn apply_rerank_scores_length_mismatch_degrades_to_fused_order() {
    let candidates = vec![rerank_candidate("a", ""), rerank_candidate("b", "")];
    let out = super::apply_rerank_scores(candidates, &[0.9], 0.45);
    assert_eq!(out.len(), 2, "mismatched scores keep every candidate");
    assert!(
        out.iter().all(|m| !m.reranked),
        "unmarked, fused order intact"
    );
}

#[test]
fn rerank_passage_carries_identity_and_capped_chunk() {
    let mut m = rerank_candidate("fn_x", "");
    m.chunk = "x".repeat(2500);
    let passage = super::rerank_passage(&m);
    assert!(passage.starts_with("fn_x\n"));
    assert!(passage.chars().count() <= 1100, "chunk head capped at 1000");
    let bare = super::rerank_passage(&rerank_candidate("fn_y", ""));
    assert!(bare.contains("src/fn_y.rs") && bare.contains("[cairn]"));
}

#[test]
fn punctuated_prefix_and_leading_wildcard_search_consistently() {
    assert!(!is_fts_prefix_pattern("foo.bar*"));
    assert_eq!(pattern_to_fts("foo.bar*").as_deref(), Some("\"foo bar\"*"));

    let dir = std::env::temp_dir().join(format!(
        "cairn-search-wild-{}-{}",
        std::process::id(),
        Instant::now().elapsed().as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("dir");
    let conn = cairn_store::schema::open_initialized(&dir.join("store.kg")).expect("store");
    conn.execute(
        "INSERT INTO repos (id, name, path) VALUES ('r1', 'r1', '.')",
        [],
    )
    .expect("repo");
    conn.execute(
        "INSERT INTO files (id, repo_id, path, language) VALUES ('f1', 'r1', 'src/h.py', 'python')",
        [],
    )
    .expect("file");
    conn.execute(
        "INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end) \
         VALUES ('s1', 'f1', 'RequestHandlerFactory', 'RequestHandlerFactory', 'class', 1, 5)",
        [],
    )
    .expect("symbol");
    let rows = super::search_symbols(&conn, "*Handler", None, 20).expect("search");
    drop(conn);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].name, "RequestHandlerFactory");
}

#[test]
fn server_embed_reports_redirects_distinctly() {
    let base = serve_once(
        "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:9999/v1/embeddings\r\n\
         Content-Length: 14\r\n\r\n<html>redirect"
            .to_string(),
    );
    let err = super::server_embed(&["a".into()], &base, "bge-m3", None).expect_err("redirect");
    assert!(err.contains("redirect") && err.contains("302"), "{err}");
}

#[test]
fn ann_query_filters_by_model_and_falls_back_to_brute_when_empty() {
    let dir = std::env::temp_dir().join(format!(
        "cairn-ann-fallback-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("dir");
    let conn = cairn_store::schema::open_initialized(&dir.join("store.kg")).expect("store");
    conn.execute(
        "INSERT INTO repos (id, name, path) VALUES ('r1', 'r1', '.')",
        [],
    )
    .expect("repo");
    conn.execute(
        "INSERT INTO files (id, repo_id, path, language) VALUES ('f1', 'r1', 'src/a.py', 'python')",
        [],
    )
    .expect("file");
    conn.execute(
        "INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end) \
         VALUES ('sa', 'f1', 'alpha_fn', 'alpha_fn', 'function', 1, 5), \
                ('sb', 'f1', 'beta_fn', 'beta_fn', 'function', 6, 10)",
        [],
    )
    .expect("symbols");

    let q_floats: Vec<f32> = hash_vec("alpha_fn").iter().map(|v| *v as f32).collect();
    let q_blob = floats_to_blob(&q_floats);
    conn.execute(
        "INSERT INTO embeddings (symbol_id, model, dim, vec, chunk, content_hash) \
         VALUES ('sa', 'a-b', 256, ?1, 'chunk-a', 'h1'), \
                ('sb', 'a_b', 256, ?1, 'chunk-b', 'h2'), \
                ('sa', 'other-model', 256, ?1, 'stale-other', 'h3'), \
                ('sa', 'hash-256-v1', 256, ?1, 'chunk-hash', 'h4')",
        rusqlite::params![q_blob],
    )
    .expect("embeddings");

    // Colliding table populated only for a_b; querying a-b must not return sb and must fall back to sa.
    cairn_store::vec0::rebuild_index(&conn, "a_b", cairn_store::vec0::VecSource::Embeddings)
        .expect("rebuild a_b");
    let env_a = SemanticEnv {
        fusion_enabled: false,
        model: "a-b".to_string(),
        ann_enabled: true,
        ..env_hash()
    };
    let hits_a = semantic_search(&conn, "alpha_fn", 5, 0.0, &env_a);
    assert_eq!(hits_a.len(), 1);
    assert_eq!(hits_a[0].id, "sa");
    assert_eq!(hits_a[0].chunk, "chunk-a");

    // Empty vec0 table for hash-256-v1 must fall back to brute scan.
    conn.execute_batch(
        "CREATE VIRTUAL TABLE vec_hash_256_v1 USING vec0(embedding float[256] distance_metric=cosine);",
    )
    .expect("empty vec0");
    let env_h = SemanticEnv {
        fusion_enabled: false,
        ann_enabled: true,
        ..env_hash()
    };
    let hits_h = semantic_search(&conn, "alpha_fn", 5, 0.0, &env_h);
    assert_eq!(hits_h.len(), 1);
    assert_eq!(hits_h[0].id, "sa");
    assert_eq!(hits_h[0].chunk, "chunk-hash");

    // Populated vec0 table must still pick hash-256-v1's chunk, not other-model's chunk.
    cairn_store::vec0::rebuild_index(&conn, HASH_MODEL, cairn_store::vec0::VecSource::Embeddings)
        .expect("rebuild hash");
    let hits_ann = semantic_search(&conn, "alpha_fn", 5, 0.0, &env_h);
    assert_eq!(hits_ann.len(), 1);
    assert_eq!(hits_ann[0].chunk, "chunk-hash");

    drop(conn);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ann_metadata_lookup_chunks_above_batch_boundary() {
    let dir = std::env::temp_dir().join(format!(
        "cairn-ann-chunk-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("dir");
    let conn = cairn_store::schema::open_initialized(&dir.join("store.kg")).expect("store");
    conn.execute(
        "INSERT INTO repos (id, name, path) VALUES ('r1', 'r1', '.')",
        [],
    )
    .expect("repo");
    conn.execute(
        "INSERT INTO files (id, repo_id, path, language) VALUES ('f1', 'r1', 'src/a.py', 'python')",
        [],
    )
    .expect("file");
    let q_blob = floats_to_blob(&[1.0, 0.0]);
    let mut hits = Vec::with_capacity(950);
    let tx = conn.unchecked_transaction().expect("tx");
    for i in 0..950 {
        let id = format!("sym_{i}");
        tx.execute(
            "INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end) \
             VALUES (?1, 'f1', ?1, ?1, 'function', 1, 2)",
            [&id],
        )
        .expect("sym");
        tx.execute(
            "INSERT INTO embeddings (symbol_id, model, dim, vec, chunk, content_hash) \
             VALUES (?1, ?2, 2, ?3, ?4, ?1)",
            rusqlite::params![&id, HASH_MODEL, &q_blob, format!("chunk_{i}")],
        )
        .expect("emb");
        hits.push((id, 0.9));
    }
    tx.commit().expect("commit");

    let out = super::candidates_from_ann_hits(&conn, HASH_MODEL, &hits, 0.5);
    drop(conn);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(out.len(), 950);
    assert_eq!(out[949].chunk, "chunk_949");
}

#[test]
fn offline_semantic_env_skips_server_probes() {
    let _guard = crate::EMBED_ENV_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let saved_backend = std::env::var("CAIRN_EMBED_BACKEND").ok();
    let saved_url = std::env::var("CAIRN_EMBED_BASE_URL").ok();
    // SAFETY: serialized by EMBED_ENV_LOCK; restored below.
    unsafe {
        std::env::set_var("CAIRN_EMBED_BACKEND", "server");
        std::env::set_var("CAIRN_EMBED_BASE_URL", "http://127.0.0.1:1/v1");
    }
    let env = super::offline_semantic_env(Some(false));
    // SAFETY: restoring saved values under EMBED_ENV_LOCK.
    unsafe {
        match saved_backend {
            Some(v) => std::env::set_var("CAIRN_EMBED_BACKEND", v),
            None => std::env::remove_var("CAIRN_EMBED_BACKEND"),
        }
        match saved_url {
            Some(v) => std::env::set_var("CAIRN_EMBED_BASE_URL", v),
            None => std::env::remove_var("CAIRN_EMBED_BASE_URL"),
        }
    }
    assert_eq!(env.backend, EffectiveBackend::Hash);
    assert_eq!(env.model, HASH_MODEL);
    assert!(env.server_base_url.is_none());
}
