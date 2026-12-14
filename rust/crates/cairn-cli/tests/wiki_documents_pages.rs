// F4
//! Document page contract: show, remove, status counting, redaction before
//! storage, and what text reaches the embedding backend.

mod common;

use common::{DocFixture, FakeServer, no_backend_env, run_cairn};

/// A note holding every redaction shape TC-030 names; the never-closed private
/// block comes last so the other shapes survive to be redacted individually.
const REDACTION_NOTE: &str = "# Plan\n\n<private>\nfirst plan block\n</private>\n\napi_key = \"value-0123456789abcdefghij\"\n\npostgres://user:pgpass123456@localhost/app\n\nBearer Rrrrrrrrrrrrrrrrrrrrrrrrrr\n\n-----BEGIN PRIVATE KEY-----\nMIIBCgKCAQEA\n-----END PRIVATE KEY-----\n\ngithub_pat_Abcdefghij0123456789ABCD\n\n## Setup with token = \"tokensecretvalue123456\"\n\nsetup body\n\n<private>\nnever closed block\n";

#[test]
fn remove_an_unknown_id_deletes_nothing() {
    let fx = DocFixture::new("docpg-remove-miss");
    fx.write("a.md", b"# A\n\nbody a\n");
    fx.write("b.md", b"# B\n\nbody b\n");
    let run = fx.wiki(&[], &["wiki", "import", fx.docs.to_str().expect("docs")]);
    assert!(run.ok(), "{}", run.report());
    let before = fx.status();
    let run = fx.wiki(&[], &["wiki", "remove", "wiki/documents/ghost"]);
    assert_eq!(run.code, Some(1), "{}", run.report());
    assert!(
        run.stderr
            .contains("Error: no document page with id 'wiki/documents/ghost'."),
        "{}",
        run.stderr
    );
    assert!(run.stdout.is_empty(), "{}", run.stdout);
    let after = fx.status();
    assert_eq!(before.stdout, after.stdout, "nothing may change");
    let show = fx.wiki(&[], &["wiki", "show", "wiki/documents/a"]);
    assert!(show.ok(), "{}", show.report());
}

#[test]
fn import_redacts_before_storing_title_text_contents_and_passages() {
    let fx = DocFixture::new("docpg-redact-store");
    fx.write("plan.md", REDACTION_NOTE.as_bytes());
    let run = fx.wiki(&[], &["wiki", "import", fx.docs.to_str().expect("docs")]);
    assert!(run.ok(), "{}", run.report());
    let show = fx.wiki(&[], &["wiki", "show", "wiki/documents/plan"]);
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
    let run = fx.wiki(&[], &["wiki", "search", "pgpass123456"]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("No document passages matching 'pgpass123456'."),
        "{}",
        run.stdout
    );
    assert!(
        !run.stdout.contains("document passage(s) for"),
        "{}",
        run.stdout
    );
}

#[test]
fn import_redacts_a_title_read_from_the_format_properties() {
    let fx = DocFixture::new("docpg-redact-title");
    fx.copy_fixture("secret-title.docx", "secret-title.docx");
    let run = fx.wiki(&[], &["wiki", "import", fx.docs.to_str().expect("docs")]);
    assert!(run.ok(), "{}", run.report());
    let show = fx.wiki(&[], &["wiki", "show", "wiki/documents/secret-title"]);
    assert!(show.ok(), "{}", show.report());
    assert!(show.stdout.contains("[REDACTED_SECRET]"), "{}", show.stdout);
    assert!(
        !show.stdout.contains("ghp_Abcdefghij0123456789"),
        "{}",
        show.stdout
    );
    let run = fx.wiki(&[], &["wiki", "search", "ghp_Abcdefghij0123456789"]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains("No document passages matching"),
        "{}",
        run.stdout
    );
    assert!(
        !run.stdout.contains("document passage(s) for"),
        "{}",
        run.stdout
    );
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
            "wiki",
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
    let show = fx.wiki(&[], &["wiki", "show", "wiki/documents/secret"]);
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
    let status = fx.status();
    assert!(
        status.stdout.contains("imported-as-written=1"),
        "{}",
        status.stdout
    );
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
    let run = fx.wiki(&[], &["wiki", "import", fx.docs.to_str().expect("docs")]);
    assert!(run.ok(), "{}", run.report());
    let show = fx.wiki(&[], &["wiki", "show", "wiki/documents/nested"]);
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
    let plain = fx.wiki(&[], &["wiki", "show", "wiki/documents/plain"]);
    assert!(plain.ok(), "{}", plain.report());
    assert!(
        plain.stdout.starts_with("plain\nSource: "),
        "{}",
        plain.stdout
    );
    assert!(!plain.stdout.contains("Contents:"), "{}", plain.stdout);
    let redacted = fx.wiki(&[], &["wiki", "show", "wiki/documents/redacted"]);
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
    let run = fx.wiki(&[], &["wiki", "import", fx.docs.to_str().expect("docs")]);
    assert!(run.ok(), "{}", run.report());
    let show = fx.wiki(&[], &["wiki", "show", "wiki/documents/ghost"]);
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
fn status_reports_pages_passages_awaiting_and_as_written() {
    let fx = DocFixture::new("docpg-status");
    fx.write("d1.md", b"# D1\n\none\n\n## S\none two\n");
    fx.write("d2.md", b"# D2\n\none\n\n## S\none two\n");
    fx.write("d3.md", b"# D3\n\none\n");
    let docs = fx.docs.to_str().expect("docs");
    let env = no_backend_env();
    let run = fx.wiki(&env, &["wiki", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains(
            "Embedded 0 passage(s); 5 awaiting embedding -- run `cairn wiki import PATH` again once an embedding backend is available."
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
            "wiki",
            "import",
            as_written.to_str().expect("d4"),
            "--no-redact",
        ],
    );
    assert!(run.ok(), "{}", run.report());
    let status = fx.status();
    assert!(
        status
            .stdout
            .contains("Document pages: 4  passages=7  awaiting-embedding=5  imported-as-written=1"),
        "{}",
        status.stdout
    );
    let fifth = fx.write(
        "d5.md",
        b"# D5\n\none\n\n## S\none two\n\n## T\none two three\n",
    );
    let run = fx.wiki(&env, &["wiki", "import", fifth.to_str().expect("d5")]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains(
            "Embedded 0 passage(s); 3 awaiting embedding -- run `cairn wiki import PATH` again once an embedding backend is available."
        ),
        "{}",
        run.stdout
    );
    let status = fx.status();
    assert!(
        status.stdout.contains(
            "Document pages: 5  passages=10  awaiting-embedding=8  imported-as-written=1"
        ),
        "{}",
        status.stdout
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
            "wiki",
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
    let mut pairs: Vec<(&str, String)> = vec![("CAIRN_DB", fx.db.clone())];
    pairs.extend(server.env());
    let status = run_cairn(
        &fx.home,
        Some(&fx.ws),
        &pairs,
        &["wiki", "status", "--knowledge", &fx.knowledge],
        None,
    );
    assert!(
        status.stdout.contains("awaiting-embedding=0"),
        "{}",
        status.stdout
    );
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
    let run = fx.wiki(&[], &["wiki", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    let status = fx.status();
    assert!(
        status
            .stdout
            .contains("Document pages: 3  passages=7  awaiting-embedding=0"),
        "{}",
        status.stdout
    );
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
    let run = fx.wiki(&[], &["wiki", "remove", "wiki/documents/mid"]);
    assert!(run.ok(), "{}", run.report());
    assert_eq!(
        run.stdout,
        "Removed document page 'wiki/documents/mid' and its 2 passage(s).\n"
    );
    let status = fx.status();
    assert!(
        status
            .stdout
            .contains("Document pages: 2  passages=5  awaiting-embedding=0"),
        "{}",
        status.stdout
    );
    assert_eq!(vector_count("wiki/documents/mid"), 0);
    assert_eq!(vector_count("wiki/documents/first"), 3);
    assert_eq!(vector_count("wiki/documents/last"), 2);
    let no_backend = no_backend_env();
    let run = fx.wiki(&no_backend, &["wiki", "search", "midone"]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("No document passages matching 'midone'."),
        "{}",
        run.stdout
    );
    let show = fx.wiki(&[], &["wiki", "show", "wiki/documents/mid"]);
    assert_eq!(show.code, Some(1), "{}", show.report());
    for (id, marker) in [
        ("wiki/documents/first", "firsttwo"),
        ("wiki/documents/last", "lasttwo"),
    ] {
        let show = fx.wiki(&[], &["wiki", "show", id]);
        assert!(show.ok(), "{}", show.report());
        let run = fx.wiki(&no_backend, &["wiki", "search", marker]);
        assert!(run.ok(), "{}", run.report());
        assert!(
            run.stdout.contains(&format!("page: {id}")),
            "{}",
            run.stdout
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
            "wiki",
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
    let run = run_cairn(
        &fx.home,
        Some(&fx.ws),
        &server.env(),
        &[
            "wiki",
            "search",
            "plain step text",
            "--db",
            &fx.db,
            "--knowledge",
            &fx.knowledge,
        ],
        None,
    );
    assert!(run.ok(), "{}", run.report());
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
        "wiki",
        "import",
        docs,
        "--db",
        &fx.db,
        "--knowledge",
        &fx.knowledge,
    ];
    let run = run_cairn(&fx.home, Some(&fx.ws), &env, &import_args, None);
    assert!(run.ok(), "{}", run.report());
    let search_args = [
        "wiki",
        "search",
        "model free",
        "--db",
        &fx.db,
        "--knowledge",
        &fx.knowledge,
    ];
    let run = run_cairn(&fx.home, Some(&fx.ws), &env, &search_args, None);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains("page: wiki/documents/note"),
        "{}",
        run.stdout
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
    let run = fx.wiki(&no_backend, &["wiki", "import", docs]);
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
    let run = fx.wiki(&no_backend, &["wiki", "search", "streamed"]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains("page: wiki/documents/good"),
        "{}",
        run.stdout
    );
    assert!(run.stderr.is_empty(), "{}", run.stderr);
    let run = fx.wiki(&no_backend, &["wiki", "search", "absentword"]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("No document passages matching 'absentword'."),
        "{}",
        run.stdout
    );
    assert!(run.stderr.is_empty(), "{}", run.stderr);
    let missing = fx.ws.join("missing-store.kg");
    let missing_args = [
        "wiki",
        "search",
        "streamed",
        "--knowledge",
        &fx.knowledge,
        "--db",
        missing.to_str().expect("missing"),
    ];
    let run = run_cairn(
        &fx.home,
        Some(&fx.ws),
        &[] as &[(&str, &str)],
        &missing_args,
        None,
    );
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("Document search is unavailable: this workspace has no store database yet."),
        "{}",
        run.stdout
    );
    assert!(run.stderr.is_empty(), "{}", run.stderr);
    for command in ["show", "remove"] {
        let run = fx.wiki(&[], &["wiki", command, "wiki/documents/ghost"]);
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
    assert!(run.stdout.contains("Document pages:"), "{}", run.stdout);
    assert!(run.stderr.is_empty(), "{}", run.stderr);
    let run = fx.wiki(&[], &["wiki", "search", "streamed", "--limit", "0"]);
    assert_eq!(run.code, Some(2), "{}", run.report());
    assert!(run.stderr.contains("--limit"), "{}", run.stderr);
    assert!(run.stdout.is_empty(), "{}", run.stdout);
}
