//! Golden parity: the retained symbol pipeline reproduces the frozen ranking
//! oracle `rust/golden/search/symbol_rankings.json` over its checked-in stores.

mod common;

use std::fs;
use std::path::Path;

use cairn_query::tools_search as ts;
use serde_json::{Value, json};

use common::{TempStore, repo_root};

fn oracle(root: &Path) -> Value {
    let path = root.join("rust/golden/search/symbol_rankings.json");
    serde_json::from_str(
        &fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display())),
    )
    .expect("oracle json")
}

fn sorted_by_json(rows: &[Value]) -> Vec<Value> {
    let mut rows = rows.to_vec();
    rows.sort_by_cached_key(|row| row.to_string());
    rows
}

#[test]
fn keyword_ranking_matches_the_oracle() {
    let root = repo_root();
    let section = &oracle(&root)["keyword"];
    let entries = section["entries"].as_array().expect("keyword entries");
    assert!(entries.len() >= 5, "expected >=5 keyword spike queries");
    let limit = section["limit"].as_i64().expect("limit");
    let shown = section["shown"].as_u64().expect("shown") as usize;

    let store_src = root.join(section["store"].as_str().expect("store"));
    let temp = TempStore::from_fixture(&store_src, "lex");
    let conn = cairn_store::conn::open_read_only(&temp.db(&store_src)).expect("open store");

    for entry in entries {
        let pattern = entry["pattern"].as_str().expect("pattern");
        let rows = ts::keyword_symbols(&conn, pattern, None, limit).expect("keyword ranking");
        let shown_rows: Vec<Value> = rows
            .iter()
            .take(shown)
            .map(|r| {
                json!({
                    "kind": r.kind,
                    "name": r.name,
                    "file": r.file_path,
                    "line": r.line_start,
                    "repo": r.repo,
                })
            })
            .collect();
        assert_eq!(
            rows.len() as u64,
            entry["total"].as_u64().expect("total"),
            "total differs from oracle for pattern {pattern:?}"
        );
        // The source capture compared sorted lines, so shown rows are a set.
        assert_eq!(
            sorted_by_json(&shown_rows),
            sorted_by_json(entry["rows"].as_array().expect("rows")),
            "shown rows differ from oracle for pattern {pattern:?}"
        );
    }
}

#[test]
fn hybrid_ranking_matches_the_oracle() {
    let root = repo_root();
    let section = &oracle(&root)["hybrid"];
    let entries = section["entries"].as_array().expect("hybrid entries");
    assert!(
        entries.len() >= 3,
        "expected >=3 hybrid spike queries, found {}",
        entries.len()
    );
    // The replay env below must encode the capture pins: hash backend, rerank off.
    assert_eq!(section["env_pins"]["CAIRN_EMBED_BACKEND"], "hash");
    assert_eq!(section["env_pins"]["CAIRN_RERANK"], "0");
    let threshold = section["threshold"].as_f64().expect("threshold");

    let env = ts::SemanticEnv {
        fusion_enabled: true,
        backend: ts::EffectiveBackend::Hash,
        hash_fallback: false,
        native_cold: false,
        model: ts::HASH_MODEL.to_string(),
        rerank_on: false,
        rerank_override: None,
        reranker_available: false,
        ann_enabled: true,
        min_margin: 0.45,
        server_base_url: None,
        server_api_key: None,
    };

    let store_src = root.join(section["store"].as_str().expect("store"));
    let temp = TempStore::from_fixture(&store_src, "sem");
    let conn = cairn_store::conn::open_read_only(&temp.db(&store_src)).expect("open store");

    for entry in entries {
        let query = entry["query"].as_str().expect("query");
        let limit = entry["limit"].as_u64().expect("limit") as usize;
        let matches = ts::hybrid_symbols(&conn, query, limit, threshold, &env);
        let dense_error = ts::take_dense_error();
        let actual: Vec<Value> = matches
            .iter()
            .map(|m| {
                let provenance = if m.reranked { "rerank" } else { &m.provenance };
                let chunk_line = m.chunk.split('\n').next().filter(|line| !line.is_empty());
                json!({
                    "provenance": provenance,
                    "score": format!("{:.2}", m.score),
                    "kind": m.kind,
                    "name": m.qualified_name.as_deref().unwrap_or(&m.name),
                    "file": m.file_path.rsplit('/').next().unwrap_or(""),
                    "repo": m.repo,
                    "chunk_line": chunk_line,
                })
            })
            .collect();
        assert_eq!(
            Value::Array(actual),
            entry["matches"],
            "ranked matches differ from oracle for query {query:?}"
        );
        assert_eq!(
            json!(dense_error),
            entry["dense_error"],
            "dense error differs from oracle for query {query:?}"
        );
    }
}
