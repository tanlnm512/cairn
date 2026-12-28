//! Backend stamps and what a full index keeps of the stored vectors.

mod common;

use std::ffi::OsStr;
use std::fs;
use std::path::PathBuf;

use common::EmbedEnv;

use cairn_build::embeddings::current_model;
use cairn_query::tools_search;
use rusqlite::Connection;

fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .join("rust/golden/embed")
}

/// Copy the checked-in fixture (pre-embed store + corpus) to a scratch dir.
fn stage(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "cairn-embed-parity-{tag}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).expect("temp dir");
    let db = dir.join("rust.kg");
    fs::copy(golden_dir().join("embed-corpus.kg"), &db).expect("copy store");
    let corpus = dir.join("corpus");
    copy_tree(&golden_dir().join("corpus"), &corpus);
    // The workspace marker is not checked in (a nested .git is a repo
    // boundary); discovery only needs it to exist.
    fs::create_dir_all(corpus.join(".git")).expect("git marker");
    (dir, db, corpus)
}

fn copy_tree(src: &PathBuf, dst: &PathBuf) {
    fs::create_dir_all(dst).expect("mkdir");
    for entry in fs::read_dir(src).expect("read_dir") {
        let entry = entry.expect("entry");
        let target = dst.join(entry.file_name());
        if entry.file_type().expect("type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).expect("copy file");
        }
    }
}

// --- native stamp parity -------------------------------------------------------

/// One configuration yields one stamp on both legs: the native stamp on a
/// warm cache, the hash stamp on a cold one (feature builds); feature-off
/// builds reject the name on both legs.
#[test]
fn native_config_stamps_both_legs_identically() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "cairn-native-parity-{}-{nanos}",
        std::process::id()
    ));
    let _env = EmbedEnv::set_os(&[
        ("CAIRN_EMBED_BACKEND", Some(OsStr::new("native"))),
        ("FASTEMBED_CACHE_DIR", Some(root.as_os_str())),
        ("HF_HOME", None),
    ]);

    #[cfg(feature = "local-embed")]
    {
        // Cold cache: both legs resolve the hash fallback under one stamp.
        let query_env = tools_search::semantic_env();
        let corpus_model = current_model().expect("corpus env");
        assert_eq!(query_env.model, corpus_model);
        assert_eq!(query_env.model, tools_search::HASH_MODEL);
        assert!(query_env.native_cold);

        // Warm cache (fake snapshot — resolution only, no model construction):
        // both legs carry the native stamp.
        let commit = "0123456789abcdef";
        let repo = root.join("models--BAAI--bge-m3");
        fs::create_dir_all(repo.join("refs")).expect("refs dir");
        fs::write(repo.join("refs").join("main"), commit).expect("ref");
        let onnx = repo.join("snapshots").join(commit).join("onnx");
        fs::create_dir_all(&onnx).expect("snapshot dir");
        fs::write(onnx.join("model.onnx"), b"x").expect("model");
        fs::write(onnx.join("model.onnx_data"), b"x").expect("weights");
        let query_env = tools_search::semantic_env();
        let corpus_model = current_model().expect("corpus env");
        assert_eq!(query_env.model, corpus_model);
        assert_eq!(query_env.model, tools_search::NATIVE_MODEL);
        assert!(!query_env.native_cold);
    }

    #[cfg(not(feature = "local-embed"))]
    {
        // Both legs reject the name, naming the cargo feature.
        let query_env = tools_search::semantic_env();
        assert_eq!(
            query_env.backend,
            tools_search::EffectiveBackend::Unavailable
        );
        let err = current_model().expect_err("feature-off native must not embed");
        assert!(err.contains("local-embed"), "{err}");
    }

    let _ = fs::remove_dir_all(root);
}

#[test]
fn full_build_drops_code_vectors_and_keeps_the_knowledge_side() {
    const CODE_ROWS: &str =
        "SELECT (SELECT COUNT(*) FROM embeddings) + (SELECT COUNT(*) FROM embeddings_mv)";
    const KNOWLEDGE_ROWS: &str = "SELECT (SELECT COUNT(*) FROM knowledge_embeddings) \
         + (SELECT COUNT(*) FROM memory_embeddings) + (SELECT COUNT(*) FROM document_embeddings)";
    let (dir, db, corpus) = stage("carry");
    let ws = corpus.to_str().expect("ws").to_string();
    let dbp = db.to_str().expect("db").to_string();
    let count = |sql: &str| -> i64 {
        Connection::open(&db)
            .and_then(|conn| conn.query_row(sql, [], |r| r.get(0)))
            .expect("count")
    };
    cairn_build::builder::build_graph_with(&ws, &dbp, None, None, |_, _| Ok(())).expect("build 1");
    Connection::open(&db)
        .expect("conn")
        .execute_batch(
            "INSERT INTO embeddings (symbol_id, model, dim, vec, chunk)
                 SELECT id, 'm', 1, X'3F800000', 'x' FROM symbols;
             INSERT INTO embeddings_mv (symbol_id, model, vector_kind, dim, vec, chunk)
                 SELECT id, 'm', 'name', 1, X'3F800000', 'x' FROM symbols;
             INSERT INTO knowledge_embeddings (doc_id, model, dim, vec, chunk)
                 VALUES ('k', 'm', 1, X'3F800000', 'x');
             INSERT INTO memory_embeddings (doc_id, model, dim, vec, chunk)
                 VALUES ('mem', 'm', 1, X'3F800000', 'x');
             INSERT INTO document_embeddings (doc_id, passage_index, model, dim, vec)
                 VALUES ('d', 0, 'm', 1, X'3F800000');",
        )
        .expect("seed vectors");
    assert!(count(CODE_ROWS) > 0, "fixture");

    cairn_build::builder::build_graph_with(&ws, &dbp, None, None, |_, _| Ok(())).expect("build 2");

    assert_eq!(count(CODE_ROWS), 0);
    assert_eq!(count(KNOWLEDGE_ROWS), 3);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn unknown_backend_names_error_instead_of_degrading() {
    let _env = EmbedEnv::set(&[("CAIRN_EMBED_BACKEND", Some("hysh"))]);
    let err = current_model().expect_err("unknown name must error");
    assert!(err.contains("unknown CAIRN_EMBED_BACKEND 'hysh'"), "{err}");
}
