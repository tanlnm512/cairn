//! Search-family tool semantics.

use std::time::Instant;

use super::{
    cosine_scan, floats_to_blob, is_fts_prefix_pattern, keyword_symbols, pattern_to_fts, rrf_fuse,
};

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
    let rows = keyword_symbols(&conn, "*Handler", None, 20).expect("search");
    drop(conn);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].name, "RequestHandlerFactory");
}
