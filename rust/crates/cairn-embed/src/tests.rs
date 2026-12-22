//! Embedding backend semantics.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;
use std::time::{Duration, Instant};

use super::*;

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
    let _guard = crate::EMBED_ENV_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let err = super::parse_http_url("http://gpu.internal:8000/v1").expect_err("remote cleartext");
    assert!(err.contains("gpu.internal"), "{err}");
    assert!(err.contains("CAIRN_EMBED_ALLOW_REMOTE_HTTP=1"), "{err}");
    let saved = std::env::var("CAIRN_EMBED_ALLOW_REMOTE_HTTP").ok();
    // SAFETY: serialized by EMBED_ENV_LOCK; restored before returning.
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
    let _guard = crate::EMBED_ENV_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let saved_base = std::env::var("CAIRN_EMBED_BASE_URL").ok();
    let saved_opt = std::env::var("CAIRN_EMBED_ALLOW_REMOTE_HTTP").ok();
    // SAFETY: serialized by EMBED_ENV_LOCK; restored before returning.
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
    assert!(probe_server(&base, "bge-m3", None));
    assert!(!probe_server(&base, "other-model", None));
    assert!(!probe_server("http://127.0.0.1:1", "bge-m3", None));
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
fn unreachable_server_fails_after_bounded_retries() {
    let started = Instant::now();
    let err = super::server_embed(&["a".into()], "http://127.0.0.1:1", "m", None)
        .expect_err("unreachable");
    assert!(err.contains("unreachable after 3 retries"), "{err}");
    // Backoff schedule 0.5 + 1.0 + 2.0 elapses between the four attempts.
    assert!(started.elapsed() >= Duration::from_secs_f64(3.4));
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
