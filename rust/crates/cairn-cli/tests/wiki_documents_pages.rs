// F4
//! Document page contract: show, remove, page counting, redaction before
//! storage, and what text reaches the embedding backend.

mod common;

use cairn_query::tools_km::Bundle;
use common::{DocFixture, FakeServer, borrowed, no_backend_env, run_cairn};
use serde_json::json;

/// A note holding every redaction shape TC-030 names; the never-closed private
/// block comes last so the other shapes survive to be redacted individually.
const REDACTION_NOTE: &str = "# Plan\n\n<private>\nfirst plan block\n</private>\n\napi_key = \"value-0123456789abcdefghij\"\n\npostgres://user:pgpass123456@localhost/app\n\nBearer Rrrrrrrrrrrrrrrrrrrrrrrrrr\n\n-----BEGIN PRIVATE KEY-----\nMIIBCgKCAQEA\n-----END PRIVATE KEY-----\n\ngithub_pat_Abcdefghij0123456789ABCD\n\n## Setup with token = \"tokensecretvalue123456\"\n\nsetup body\n\n<private>\nnever closed block\n";

#[test]
fn remove_an_unknown_id_deletes_nothing() {
    let fx = DocFixture::new("docpg-remove-miss");
    fx.write("a.md", b"# A\n\nbody a\n");
    fx.write("b.md", b"# B\n\nbody b\n");
    let run = fx.wiki(
        &[],
        &["knowledge", "import", fx.docs.to_str().expect("docs")],
    );
    assert!(run.ok(), "{}", run.report());
    let before = fx.document_pages();
    let run = fx.wiki(&[], &["knowledge", "remove", "wiki/documents/ghost"]);
    assert_eq!(run.code, Some(1), "{}", run.report());
    assert!(
        run.stderr
            .contains("Error: no document page with id 'wiki/documents/ghost'."),
        "{}",
        run.stderr
    );
    assert!(run.stdout.is_empty(), "{}", run.stdout);
    assert_eq!(fx.document_pages(), before, "nothing may change");
    let show = fx.wiki(&[], &["knowledge", "show", "wiki/documents/a"]);
    assert!(show.ok(), "{}", show.report());
}

#[test]
fn import_redacts_before_storing_title_text_contents_and_passages() {
    let fx = DocFixture::new("docpg-redact-store");
    fx.write("plan.md", REDACTION_NOTE.as_bytes());
    let run = fx.wiki(
        &[],
        &["knowledge", "import", fx.docs.to_str().expect("docs")],
    );
    assert!(run.ok(), "{}", run.report());
    let show = fx.wiki(&[], &["knowledge", "show", "wiki/documents/plan"]);
    assert!(show.ok(), "{}", show.report());
    assert!(show.stdout.contains("[REDACTED]"), "{}", show.stdout);
    assert!(show.stdout.contains("[REDACTED_SECRET]"), "{}", show.stdout);
    assert!(
        show.stdout
            .contains("Contents:\n- Setup with [REDACTED_SECRET]"),
        "{}",
        show.stdout
    );
    for original in [
        "first plan block",
        "never closed block",
        "value-0123456789abcdefghij",
        "pgpass123456",
        "MIIBCgKCAQEA",
        "github_pat_Abcdefghij0123456789ABCD",
        "tokensecretvalue123456",
    ] {
        assert!(
            !show.stdout.contains(original),
            "{original}: {}",
            show.stdout
        );
    }
    let answer = fx.search_docs(&[], "pgpass123456", &[]);
    assert!(answer.passages("id").is_empty(), "{}", answer.run.stdout);
}

#[test]
fn import_redacts_a_title_read_from_the_format_properties() {
    let fx = DocFixture::new("docpg-redact-title");
    fx.copy_fixture("secret-title.docx", "secret-title.docx");
    let run = fx.wiki(
        &[],
        &["knowledge", "import", fx.docs.to_str().expect("docs")],
    );
    assert!(run.ok(), "{}", run.report());
    let show = fx.wiki(&[], &["knowledge", "show", "wiki/documents/secret-title"]);
    assert!(show.ok(), "{}", show.report());
    assert!(show.stdout.contains("[REDACTED_SECRET]"), "{}", show.stdout);
    assert!(
        !show.stdout.contains("ghp_Abcdefghij0123456789"),
        "{}",
        show.stdout
    );
    let answer = fx.search_docs(&[], "ghp_Abcdefghij0123456789", &[]);
    assert!(answer.passages("id").is_empty(), "{}", answer.run.stdout);
}

#[test]
fn import_as_written_holds_the_text_and_records_it() {
    let fx = DocFixture::new("docpg-aswritten");
    let secret = fx.write(
        "secret.md",
        b"# Secret\n\n<private>\nplan: topsecretplan\n</private>\n\nopen line\n",
    );
    let run = fx.wiki(
        &[],
        &[
            "knowledge",
            "import",
            secret.to_str().expect("secret"),
            "--no-redact",
        ],
    );
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains(
            "created  secret.md  page wiki/documents/secret, as written, 1 passage(s), 1 embedded"
        ),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("redacted"), "{}", run.stdout);
    let show = fx.wiki(&[], &["knowledge", "show", "wiki/documents/secret"]);
    assert!(show.ok(), "{}", show.report());
    assert!(
        show.stdout.contains("plan: topsecretplan"),
        "{}",
        show.stdout
    );
    let lines: Vec<&str> = show.stdout.lines().collect();
    let source_at = lines
        .iter()
        .position(|line| line.starts_with("Source: "))
        .expect("source line");
    assert_eq!(
        lines[source_at + 1],
        "Imported as written (--no-redact): private blocks and credential-shaped strings are not redacted.",
        "{}",
        show.stdout
    );
    assert_eq!(fx.document_pages().as_written, 1);
}

#[test]
fn show_prints_title_source_contents_and_text() {
    let fx = DocFixture::new("docpg-show");
    fx.write(
        "nested.md",
        b"# Outer Title\n\nintro\n\n## Section\n\nsection body\n\n### Nested\n\ndeep body\n",
    );
    fx.write("plain.md", b"no heading at all\n");
    fx.write(
        "redacted.md",
        b"# Redacted\n\npassword = \"supersecretvalue12345\"\n",
    );
    let run = fx.wiki(
        &[],
        &["knowledge", "import", fx.docs.to_str().expect("docs")],
    );
    assert!(run.ok(), "{}", run.report());
    let show = fx.wiki(&[], &["knowledge", "show", "wiki/documents/nested"]);
    assert!(show.ok(), "{}", show.report());
    assert!(
        show.stdout.starts_with("Outer Title\nSource: "),
        "{}",
        show.stdout
    );
    assert!(
        show.stdout
            .contains("\n\nContents:\n- Section\n  - Nested\n\n# Outer Title"),
        "{}",
        show.stdout
    );
    assert!(show.stdout.ends_with("deep body\n"), "{}", show.stdout);
    let plain = fx.wiki(&[], &["knowledge", "show", "wiki/documents/plain"]);
    assert!(plain.ok(), "{}", plain.report());
    assert!(
        plain.stdout.starts_with("plain\nSource: "),
        "{}",
        plain.stdout
    );
    assert!(!plain.stdout.contains("Contents:"), "{}", plain.stdout);
    let redacted = fx.wiki(&[], &["knowledge", "show", "wiki/documents/redacted"]);
    assert!(redacted.ok(), "{}", redacted.report());
    assert!(
        !redacted.stdout.contains("Imported as written"),
        "{}",
        redacted.stdout
    );
}

#[test]
fn show_an_unknown_id_fails() {
    let fx = DocFixture::new("docpg-show-miss");
    fx.write("a.md", b"# A\n\nbody\n");
    let run = fx.wiki(
        &[],
        &["knowledge", "import", fx.docs.to_str().expect("docs")],
    );
    assert!(run.ok(), "{}", run.report());
    let show = fx.wiki(&[], &["knowledge", "show", "wiki/documents/ghost"]);
    assert_eq!(show.code, Some(1), "{}", show.report());
    assert!(
        show.stderr
            .contains("Error: no document page with id 'wiki/documents/ghost'."),
        "{}",
        show.stderr
    );
    assert!(show.stdout.is_empty(), "{}", show.stdout);
}

#[test]
fn import_counts_pages_passages_awaiting_and_as_written() {
    let fx = DocFixture::new("docpg-counts");
    fx.write("d1.md", b"# D1\n\none\n\n## S\none two\n");
    fx.write("d2.md", b"# D2\n\none\n\n## S\none two\n");
    fx.write("d3.md", b"# D3\n\none\n");
    let docs = fx.docs.to_str().expect("docs");
    let env = no_backend_env();
    let run = fx.wiki(&env, &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains(
            "Embedded 0 passage(s); 5 awaiting embedding -- run `cairn knowledge import PATH` again once an embedding backend is available."
        ),
        "{}",
        run.stdout
    );
    let as_written = fx.write(
        "d4.md",
        b"# D4\n\n<private>\nd4 plan\n</private>\n\none\n\n## X\none two\n",
    );
    let run = fx.wiki(
        &[],
        &[
            "knowledge",
            "import",
            as_written.to_str().expect("d4"),
            "--no-redact",
        ],
    );
    assert!(run.ok(), "{}", run.report());
    let pages = fx.document_pages();
    assert_eq!(
        (
            pages.pages,
            pages.passages,
            pages.awaiting,
            pages.as_written
        ),
        (4, 7, 5, 1)
    );
    let fifth = fx.write(
        "d5.md",
        b"# D5\n\none\n\n## S\none two\n\n## T\none two three\n",
    );
    let run = fx.wiki(&env, &["knowledge", "import", fifth.to_str().expect("d5")]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains(
            "Embedded 0 passage(s); 3 awaiting embedding -- run `cairn knowledge import PATH` again once an embedding backend is available."
        ),
        "{}",
        run.stdout
    );
    let pages = fx.document_pages();
    assert_eq!(
        (
            pages.pages,
            pages.passages,
            pages.awaiting,
            pages.as_written
        ),
        (5, 10, 8, 1)
    );
}

#[test]
fn import_as_written_is_sent_to_the_embedding_backend_as_written() {
    let fx = DocFixture::new("docpg-embed-raw");
    let secret = fx.write(
        "secret.md",
        b"# Secret\n\n<private>\nplan: topsecretplan\n</private>\n\npassword = \"supersecretvalue12345\"\n",
    );
    let server = FakeServer::spawn();
    let run = run_cairn(
        &fx.home,
        Some(&fx.ws),
        &server.env(),
        &[
            "knowledge",
            "import",
            secret.to_str().expect("secret"),
            "--no-redact",
            "--db",
            &fx.db,
            "--knowledge",
            &fx.knowledge,
        ],
        None,
    );
    assert!(run.ok(), "{}", run.report());
    let inputs = server.recorded();
    assert!(!inputs.is_empty(), "the backend must be called");
    let everything = inputs.join("\n---\n");
    assert!(everything.contains("plan: topsecretplan"), "{}", everything);
    assert!(
        everything.contains("password = \"supersecretvalue12345\""),
        "{}",
        everything
    );
    assert!(!everything.contains("[REDACTED"), "{}", everything);
    assert_eq!(fx.document_pages_under(&server.model()).awaiting, 0);
}

#[test]
fn remove_deletes_a_page_and_its_passage_vectors_alone() {
    let fx = DocFixture::new("docpg-remove-vectors");
    fx.write(
        "first.md",
        b"# First\n\nfirstone body\n\n## Second\n\nfirsttwo body\n\n## Third\n\nfirstthree body\n",
    );
    fx.write(
        "mid.md",
        b"# Mid\n\nmidone body\n\n## Deep\n\nmidtwo body\n",
    );
    fx.write(
        "last.md",
        b"# Last\n\nlastone body\n\n## End\n\nlasttwo body\n",
    );
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    let pages = fx.document_pages();
    assert_eq!((pages.pages, pages.passages, pages.awaiting), (3, 7, 0));
    let vector_count = |doc_id: &str| -> i64 {
        let conn = rusqlite::Connection::open(&fx.db).expect("open store");
        conn.query_row(
            "SELECT COUNT(*) FROM document_embeddings WHERE doc_id = ?",
            rusqlite::params![doc_id],
            |row| row.get(0),
        )
        .expect("count")
    };
    assert_eq!(vector_count("wiki/documents/mid"), 2);
    let run = fx.wiki(&[], &["knowledge", "remove", "wiki/documents/mid"]);
    assert!(run.ok(), "{}", run.report());
    assert_eq!(
        run.stdout,
        "Removed document page 'wiki/documents/mid' and its 2 passage(s).\n"
    );
    let pages = fx.document_pages();
    assert_eq!((pages.pages, pages.passages, pages.awaiting), (2, 5, 0));
    assert_eq!(vector_count("wiki/documents/mid"), 0);
    assert_eq!(vector_count("wiki/documents/first"), 3);
    assert_eq!(vector_count("wiki/documents/last"), 2);
    let no_backend = no_backend_env();
    let answer = fx.search_docs(&no_backend, "midone", &[]);
    assert!(answer.passages("id").is_empty(), "{}", answer.run.stdout);
    let show = fx.wiki(&[], &["knowledge", "show", "wiki/documents/mid"]);
    assert_eq!(show.code, Some(1), "{}", show.report());
    for (id, marker) in [
        ("wiki/documents/first", "firsttwo"),
        ("wiki/documents/last", "lasttwo"),
    ] {
        let show = fx.wiki(&[], &["knowledge", "show", id]);
        assert!(show.ok(), "{}", show.report());
        let answer = fx.search_docs(&no_backend, marker, &[]);
        assert_eq!(
            answer.passages("page_id"),
            vec![id],
            "{}",
            answer.run.stdout
        );
    }
}

#[test]
fn import_sends_only_redacted_text_to_the_embedding_backend() {
    let fx = DocFixture::new("docpg-embed-redacted");
    let note = fx.write(
        "plan.md",
        b"# Plan\n\n<private>\nprivate plan text\n</private>\n\npassword = \"supersecretvalue12345\"\n\n## Steps\n\nplain step text\n",
    );
    let server = FakeServer::spawn();
    let run = run_cairn(
        &fx.home,
        Some(&fx.ws),
        &server.env(),
        &[
            "knowledge",
            "import",
            note.to_str().expect("note"),
            "--db",
            &fx.db,
            "--knowledge",
            &fx.knowledge,
        ],
        None,
    );
    assert!(run.ok(), "{}", run.report());
    let before_search = server.recorded();
    assert!(!before_search.is_empty(), "the backend must be called");
    let import_texts = before_search.join("\n---\n");
    assert!(import_texts.contains("[REDACTED]"), "{}", import_texts);
    assert!(
        import_texts.contains("[REDACTED_SECRET]"),
        "{}",
        import_texts
    );
    for secret in ["private plan text", "supersecretvalue12345"] {
        assert!(!import_texts.contains(secret), "{secret}: {import_texts}");
    }
    let env = server.env();
    fx.search_docs(&borrowed(&env), "plain step text", &[]);
    let search_texts: Vec<String> = server
        .recorded()
        .into_iter()
        .skip(before_search.len())
        .collect();
    assert!(
        search_texts.iter().all(|text| text == "plain step text"),
        "{search_texts:?}"
    );
}

#[test]
fn import_and_search_call_no_language_model() {
    let fx = DocFixture::new("docpg-no-llm");
    fx.write("note.md", b"# Note\n\nmodel free body\n");
    let docs = fx.docs.to_str().expect("docs");
    let agent_dir = fx.ws.join("fake-bin");
    std::fs::create_dir_all(&agent_dir).expect("agent dir");
    let agent = agent_dir.join("claude");
    std::fs::write(
        &agent,
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$CAIRN_FAKE_LLM_LOG\"\n",
    )
    .expect("agent script");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755))
            .expect("agent mode");
    }
    let probe = fx.ws.join("llm-probe.log");
    let path = format!(
        "{}:{}",
        agent_dir.to_str().expect("dir"),
        std::env::var("PATH").unwrap_or_default()
    );
    let probe_str = probe.to_str().expect("probe");
    let server = FakeServer::spawn();
    let mut env: Vec<(&str, String)> = server.env();
    env.extend([
        ("CAIRN_LLM_BACKEND", "claude".to_string()),
        ("PATH", path),
        ("CAIRN_FAKE_LLM_LOG", probe_str.to_string()),
    ]);
    let import_args = [
        "knowledge",
        "import",
        docs,
        "--db",
        &fx.db,
        "--knowledge",
        &fx.knowledge,
    ];
    let run = run_cairn(&fx.home, Some(&fx.ws), &env, &import_args, None);
    assert!(run.ok(), "{}", run.report());
    let answer = fx.search_docs(&borrowed(&env), "model free", &[]);
    assert_eq!(
        answer.passages("page_id"),
        vec!["wiki/documents/note"],
        "{}",
        answer.run.stdout
    );
    let logged = std::fs::read_to_string(&probe).unwrap_or_default();
    assert!(logged.is_empty(), "the language model was called: {logged}");
    assert!(
        server
            .recorded()
            .iter()
            .any(|text| text.contains("model free body")),
        "the embedding stand-in must see the text"
    );
}

#[test]
fn document_commands_keep_results_on_stdout_and_errors_on_stderr() {
    let fx = DocFixture::new("docpg-streams");
    fx.write("good.md", b"# Good\n\nstreamed body\n");
    fx.write("broken.docx", b"not really a docx file");
    let docs = fx.docs.to_str().expect("docs");
    let no_backend = no_backend_env();
    let run = fx.wiki(&no_backend, &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains("skipped  broken.docx"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains(
            "Imported 2 document(s): 1 created, 0 updated, 0 unchanged, 1 skipped, 0 failed."
        ),
        "{}",
        run.stdout
    );
    assert_eq!(
        run.stderr.trim(),
        "Warning: no embedding backend is available; passages are stored without embeddings.",
        "{}",
        run.stderr
    );
    let answer = fx.search_docs(&no_backend, "streamed", &[]);
    assert_eq!(
        answer.passages("page_id"),
        vec!["wiki/documents/good"],
        "{}",
        answer.run.stdout
    );
    assert!(answer.run.stderr.is_empty(), "{}", answer.run.stderr);
    for command in ["show", "remove"] {
        let run = fx.wiki(&[], &["knowledge", command, "wiki/documents/ghost"]);
        assert_eq!(run.code, Some(1), "{}", run.report());
        assert!(run.stdout.is_empty(), "{}", run.stdout);
        assert!(
            run.stderr
                .contains("Error: no document page with id 'wiki/documents/ghost'."),
            "{}",
            run.stderr
        );
    }
    let run = fx.status();
    assert!(run.ok(), "{}", run.report());
    assert!(run.has_documents_row(1), "{}", run.stdout);
    assert!(run.stderr.is_empty(), "{}", run.stderr);
}

/// Every concept file of the bundle, by id, with its bytes.
fn concept_files(knowledge: &std::path::Path) -> Vec<(String, Vec<u8>)> {
    Bundle::new(knowledge)
        .list_concepts(None)
        .into_iter()
        .map(|id| {
            let bytes = std::fs::read(knowledge.join(format!("{id}.md"))).expect("concept file");
            (id, bytes)
        })
        .collect()
}

fn link_rows(db: &str, id: &str) -> i64 {
    rusqlite::Connection::open(db)
        .expect("open store")
        .query_row(
            "SELECT COUNT(*) FROM knowledge_edges WHERE doc_id = ?1 OR related_id = ?1",
            [id],
            |row| row.get(0),
        )
        .expect("link rows")
}

fn seed(knowledge: &std::path::Path, id: &str, text: &str) {
    let path = knowledge.join(format!("{id}.md"));
    std::fs::create_dir_all(path.parent().expect("parent")).expect("concept dir");
    std::fs::write(path, text).expect("concept file");
}

#[test]
fn knowledge_shows_lists_and_removes_both_kinds() {
    let fx = DocFixture::new("docpg-both");
    let knowledge = fx.knowledge_path();
    seed(
        &knowledge,
        "knowledge/business-rule/refund-rule",
        "---\ntype: Knowledge-business-rule\ntitle: Refund rule\ndoc_status: active\ntags: [pay, refunds]\nresource: https://example.test/PAY-1\n---\n\nRefunds follow wiki/documents/other.\n",
    );
    seed(
        &knowledge,
        "knowledge/spec/plain",
        "---\ntype: Knowledge-spec\ntitle: Plain spec\ndoc_status: superseded\n---\n\nSee knowledge/business-rule/refund-rule.\n",
    );
    fx.write(
        "guide.md",
        b"# Guide\n\nintro\n\n## Section\n\nsee knowledge/business-rule/refund-rule\n",
    );
    fx.write("other.md", b"# Other\n\nother body\n");
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    let succeeds = |args: &[&str]| {
        let run = fx.wiki(&[], args);
        assert!(run.ok(), "{args:?}: {}", run.report());
        run.stdout
    };

    let documents = "  [active] Refund rule  (knowledge/business-rule/refund-rule)\n  [superseded] Plain spec  (knowledge/spec/plain)\n";
    let pages = "  [page] Guide  (wiki/documents/guide)\n  [page] Other  (wiki/documents/other)\n";
    assert_eq!(
        succeeds(&["knowledge", "list"]),
        format!("{documents}{pages}")
    );
    assert_eq!(succeeds(&["knowledge", "list", "--type", "page"]), pages);
    for (filter, value, listed) in [
        (
            "--type",
            "spec",
            "  [superseded] Plain spec  (knowledge/spec/plain)\n",
        ),
        (
            "--status",
            "active",
            "  [active] Refund rule  (knowledge/business-rule/refund-rule)\n",
        ),
        (
            "--tag",
            "pay",
            "  [active] Refund rule  (knowledge/business-rule/refund-rule)\n",
        ),
    ] {
        assert_eq!(
            succeeds(&["knowledge", "list", filter, value]),
            listed,
            "{filter}"
        );
        if filter != "--type" {
            assert_eq!(
                succeeds(&["knowledge", "list", "--type", "page", filter, value]),
                "No knowledge documents found.\n"
            );
        }
    }
    let rows: serde_json::Value =
        serde_json::from_str(&succeeds(&["knowledge", "list", "--json"])).expect("list JSON");
    let page_rows = json!([
        {"concept_id": "wiki/documents/guide", "title": "Guide", "doc_type": "page", "doc_status": null},
        {"concept_id": "wiki/documents/other", "title": "Other", "doc_type": "page", "doc_status": null},
    ]);
    assert_eq!(
        rows,
        json!([
            {"concept_id": "knowledge/business-rule/refund-rule", "title": "Refund rule", "doc_type": "business-rule", "doc_status": "active"},
            {"concept_id": "knowledge/spec/plain", "title": "Plain spec", "doc_type": "spec", "doc_status": "superseded"},
            page_rows[0],
            page_rows[1],
        ])
    );
    let rows: serde_json::Value = serde_json::from_str(&succeeds(&[
        "knowledge",
        "list",
        "--type",
        "page",
        "--json",
    ]))
    .expect("list JSON");
    assert_eq!(rows, page_rows);

    let shown = succeeds(&["knowledge", "show", "wiki/documents/guide"]);
    let (title, rest) = shown.split_once('\n').expect("title line");
    let (source, rest) = rest.split_once('\n').expect("source line");
    assert_eq!(title, "Guide", "{shown}");
    assert!(source.starts_with("Source: "), "{shown}");
    assert!(
        source.replace('\\', "/").ends_with("/docs/guide.md"),
        "{shown}"
    );
    assert_eq!(
        rest,
        "\nContents:\n- Section\n\n# Guide\n\nintro\n\n## Section\n\nsee knowledge/business-rule/refund-rule\n"
    );
    assert_eq!(
        succeeds(&["knowledge", "show", "knowledge/business-rule/refund-rule"]),
        "Refund rule\nknowledge/business-rule/refund-rule · business-rule · active\nTags: pay, refunds\nResource: https://example.test/PAY-1\n\nRefunds follow wiki/documents/other.\n"
    );
    assert_eq!(
        succeeds(&["knowledge", "show", "knowledge/spec/plain"]),
        "Plain spec\nknowledge/spec/plain · spec · superseded\n\nSee knowledge/business-rule/refund-rule.\n"
    );

    // CAIRN_KNOWLEDGE chooses the folder where --knowledge is not given.
    let from_env = [("CAIRN_KNOWLEDGE", fx.knowledge.as_str())];
    for args in [
        &["knowledge", "list", "--db", fx.db.as_str()][..],
        &[
            "knowledge",
            "show",
            "wiki/documents/guide",
            "--db",
            fx.db.as_str(),
        ][..],
    ] {
        let run = fx.run(&from_env, args);
        assert!(run.ok(), "{}", run.report());
        assert!(run.stdout.contains("Guide"), "{}", run.stdout);
    }

    let before = concept_files(&knowledge);
    assert!(link_rows(&fx.db, "wiki/documents/guide") > 0);
    assert_eq!(
        succeeds(&["knowledge", "remove", "wiki/documents/guide"]),
        "Removed document page 'wiki/documents/guide' and its 2 passage(s).\n"
    );
    assert_eq!(link_rows(&fx.db, "wiki/documents/guide"), 0);
    assert!(link_rows(&fx.db, "knowledge/spec/plain") > 0);
    assert_eq!(
        succeeds(&["knowledge", "remove", "knowledge/spec/plain"]),
        "Deleted knowledge document: knowledge/spec/plain\n"
    );
    assert_eq!(link_rows(&fx.db, "knowledge/spec/plain"), 0);
    let kept: Vec<_> = before
        .into_iter()
        .filter(|(id, _)| id != "wiki/documents/guide" && id != "knowledge/spec/plain")
        .collect();
    assert_eq!(concept_files(&knowledge), kept);
    let left = fx.document_pages();
    assert_eq!((left.pages, left.passages, left.awaiting), (1, 1, 0));

    let beside = fx.ws.join("beside/store.kg");
    let beside = beside.to_str().expect("utf8 db path");
    let in_store_folder = |args: &[&str]| {
        let run = fx.run(&[], &[args, &["--db", beside]].concat());
        assert!(run.ok(), "{args:?}: {}", run.report());
        run.stdout
    };
    in_store_folder(&["knowledge", "import", docs]);
    assert_eq!(in_store_folder(&["knowledge", "list"]), pages);
    assert!(in_store_folder(&["knowledge", "show", "wiki/documents/other"]).starts_with("Other\n"));
    in_store_folder(&["knowledge", "remove", "wiki/documents/other"]);
    assert_eq!(
        in_store_folder(&["knowledge", "list"]),
        "  [page] Guide  (wiki/documents/guide)\n"
    );
    assert!(
        fx.ws
            .join("beside/.knowledge/wiki/documents/guide.md")
            .is_file()
    );
}
