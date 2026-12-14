// F3
//! NFR-005 (TC-091): ten thousand passage vectors ranked within the budget.
//! The 200 ms budget is asserted only when the test binary was built
//! optimized (D-015); the unoptimized run asserts completeness and order.

mod common;

use std::time::{Duration, Instant};

use cairn_query::tools_documents::import::{ImportRequest, import_documents};
use cairn_query::tools_documents::search::{SearchOutcome, search_passages};
use cairn_query::tools_km::Bundle;
use rusqlite::Connection;

const PAGES: usize = 10;
const SECTIONS: usize = 1000;
const LIMIT: usize = 50;
const HIGH_THRESHOLD: f64 = 0.99;

fn corpus_body(page: usize) -> String {
    let mut text = format!("# Page {page}\n");
    for section in 1..=SECTIONS {
        text.push_str(&format!(
            "## Section {section}\ntok{page}_{section} fill{page}_{section}a fill{page}_{section}b\n"
        ));
    }
    text
}

fn write_source(dir: &std::path::Path, name: &str, body: &str) {
    std::fs::write(dir.join(name), body).expect("write source file");
}

/// Import the corpus with the hash backend and drop one passage's vector so
/// one passage awaits embedding and matches by keyword only.
fn build_workspace(dir: &std::path::Path) -> Connection {
    let docs = dir.join("docs");
    std::fs::create_dir_all(&docs).expect("docs dir");
    for page in 0..PAGES {
        write_source(&docs, &format!("page-{page}.md"), &corpus_body(page));
    }
    write_source(
        &docs,
        "sets.md",
        "# Sets\n## Set A\nalpha beta gamma delta\n## Set B\nalpha beta\n## Set C\nalpha\n## Tie Z\nsolo\n",
    );
    write_source(&docs, "zzz.md", "# Zzz\n## Last\nsolo\n");

    let request = ImportRequest {
        path: docs,
        db: dir.join("store.kg"),
        knowledge: dir.join("knowledge"),
        redact: true,
        dry_run: false,
    };
    let report = import_documents(&request, &mut |_| {}).expect("import");
    assert_eq!(report.created, PAGES + 2, "one page per source file");
    assert_eq!(report.awaiting, 0, "hash backend embeds everything");

    let conn = Connection::open(dir.join("store.kg")).expect("reopen store");
    conn.execute(
        "DELETE FROM document_embeddings WHERE doc_id = 'wiki/documents/sets' AND passage_index = 2",
        [],
    )
    .expect("drop one vector");
    conn
}

fn run_search(
    conn: &Connection,
    knowledge: &std::path::Path,
    query: &str,
    limit: usize,
) -> SearchOutcome {
    let bundle = Bundle::new(knowledge);
    search_passages(conn, &bundle, query, limit, HIGH_THRESHOLD).expect("search")
}

fn assert_page_ids(outcome: &SearchOutcome, pages: &[usize], passage_index: usize) {
    assert!(outcome.hits.len() >= pages.len(), "hits shorter than pages");
    for (hit, page) in outcome.hits.iter().zip(pages.iter()) {
        assert_eq!(hit.doc_id, format!("wiki/documents/page-{page}"));
        assert_eq!(hit.passage_index, passage_index);
    }
}

fn assert_ids(outcome: &SearchOutcome, expected: &[(&str, usize)]) {
    let hits: Vec<(&str, usize)> = outcome
        .hits
        .iter()
        .map(|hit| (hit.doc_id.as_str(), hit.passage_index))
        .collect();
    assert_eq!(hits, expected);
}

#[test]
fn search_ranks_ten_thousand_passages_within_the_budget() {
    let dir = tempfile::Builder::new()
        .prefix("cairn-wiki-documents-ranking-")
        .tempdir()
        .expect("temp dir");
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).expect("home dir");
    let _pin = common::EnvPin::new(&[
        ("CAIRN_EMBED_BACKEND", Some("hash")),
        ("CAIRN_HOME", Some(home.to_string_lossy().as_ref())),
    ]);
    let conn = build_workspace(dir.path());
    let knowledge = dir.path().join("knowledge");

    let mut best = Duration::MAX;
    for _ in 0..5 {
        let started = Instant::now();
        // The embedded text of the passage: its heading path, a newline, the text.
        let outcome = run_search(
            &conn,
            &knowledge,
            "Section 500\ntok3_500 fill3_500a fill3_500b",
            LIMIT,
        );
        best = best.min(started.elapsed());

        // The exact passage ranks first by both legs; the nine other pages
        // holding the word 500 follow, ties broken by page id (FR-012, FR-024).
        assert_eq!(outcome.hits[0].provenance, "semantic");
        assert_page_ids(&outcome, &[3, 0, 1, 2, 4, 5, 6, 7, 8, 9], 499);
        assert_eq!(outcome.passages_total, PAGES * SECTIONS + 5);
        assert_eq!(outcome.awaiting, 1);

        // Keyword ranking: how many of the query's words occur, best first.
        let sets = run_search(&conn, &knowledge, "alpha beta gamma delta", LIMIT);
        assert_ids(
            &sets,
            &[
                ("wiki/documents/sets", 0),
                ("wiki/documents/sets", 1),
                ("wiki/documents/sets", 2),
            ],
        );
        assert!(sets.hits.iter().all(|hit| hit.provenance == "lexical"));

        // A tie breaks by page id, then passage order.
        let tie = run_search(&conn, &knowledge, "solo", LIMIT);
        assert_ids(
            &tie,
            &[("wiki/documents/sets", 3), ("wiki/documents/zzz", 0)],
        );

        let limited = run_search(&conn, &knowledge, "alpha beta gamma delta", 2);
        assert_eq!(limited.hits.len(), 2);
        assert_ids(
            &limited,
            &[("wiki/documents/sets", 0), ("wiki/documents/sets", 1)],
        );
    }

    if !cfg!(debug_assertions) {
        assert!(
            best < Duration::from_millis(200),
            "best of five ranking runs {best:?} must stay under 200 ms"
        );
    }
}
