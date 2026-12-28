//! Golden parity: the symbol name ranking reproduces the frozen ranking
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
