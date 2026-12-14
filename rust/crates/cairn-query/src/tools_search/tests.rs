//! Search-family tool semantics.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;
use std::time::Instant;

use super::{
    EffectiveBackend, HASH_MODEL, NATIVE_MODEL, SemanticEnv, SemanticMatch, cosine_scan,
    exact_name_hit, floats_to_blob, fused_margin, hash_vec, is_fts_prefix_pattern, pattern_to_fts,
    render_search_symbols, render_semantic_search, round4, rrf_fuse, semantic_search,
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
