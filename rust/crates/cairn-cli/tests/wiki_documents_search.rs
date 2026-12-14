// F4
//! Document passage search on the CLI: ordering, fusion, ties, limit and
//! threshold, the keyword-only notes, and the generated-page section (FR-011,
//! FR-012, FR-013, FR-024, FR-032).

mod common;

use common::{DocFixture, FakeServer, hit_lines, no_backend_env, page_lines, run_cairn, unit};

/// The generated-page hit line the wiki search prints for a seeded page.
fn seeded_page(knowledge: &std::path::Path) -> std::path::PathBuf {
    let dir = knowledge.join("wiki/pages/yarl");
    std::fs::create_dir_all(&dir).expect("pages dir");
    let page = dir.join("overview.md");
    std::fs::write(
        &page,
        "---\ntype: Wiki-Article\ntitle: Overview\ngenerated:\n  at: 2026-10-05T00:00:00Z\ncommit_sha: headsha\n---\n# Overview\n\nGenerated prose about permeate lives here.\n",
    )
    .expect("page file");
    page
}

#[test]
fn search_prints_document_passages_after_the_page_lines() {
    let fx = DocFixture::new("docsearch-after-pages");
    seeded_page(&fx.knowledge_path());
    fx.write(
        "doc.md",
        format!(
            "{} permeate\n\n# Doc Title\n\n## Wide\n\npermeate widekeeper {}\n",
            "The opening lines of this note run before any heading appears and keep going",
            "x".repeat(230)
        )
        .as_bytes(),
    );
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["wiki", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    let run = fx.wiki(&[], &["wiki", "search", "permeate"]);
    assert!(run.ok(), "{}", run.report());
    let page_at = run
        .stdout
        .find("Overview  (wiki/pages/yarl/overview)")
        .expect("generated page line");
    let heading_at = run
        .stdout
        .find("2 document passage(s) for 'permeate':")
        .expect("passage heading");
    assert!(page_at < heading_at, "{}", run.stdout);
    let hits = hit_lines(&run.stdout);
    assert!(
        hits.iter()
            .any(|line| line.contains("Doc Title > (start of document)")),
        "{}",
        run.stdout
    );
    assert!(
        hits.iter().any(|line| line.contains("Doc Title > Wide")),
        "{}",
        run.stdout
    );
    assert!(
        page_lines(&run.stdout).contains(&"wiki/documents/doc"),
        "{}",
        run.stdout
    );
    let lines: Vec<&str> = run.stdout.lines().collect();
    let wide_hit = lines
        .windows(3)
        .find(|window| {
            window[0].contains("Doc Title > Wide") && window[1].trim() == "page: wiki/documents/doc"
        })
        .expect("wide passage block");
    let excerpt = wide_hit[2].trim();
    assert!(excerpt.ends_with('\u{2026}'), "{}", run.stdout);
    assert!(excerpt.chars().count() <= 201, "{}", run.stdout);
    let run = fx.wiki(&[], &["wiki", "search", "widekeeper"]);
    assert!(run.ok(), "{}", run.report());
    let no_page_at = run
        .stdout
        .find("No wiki page matching 'widekeeper'.")
        .expect("page section line");
    let heading_at = run
        .stdout
        .find("1 document passage(s) for 'widekeeper':")
        .expect("passage heading");
    assert!(no_page_at < heading_at, "{}", run.stdout);
    assert!(run.stdout.contains("Doc Title > Wide"), "{}", run.stdout);
}

#[test]
fn search_honours_the_limit_and_defaults_to_twenty() {
    let fx = DocFixture::new("docsearch-limit");
    let mut note = String::from("# Repeated\n");
    for section in 1..=25 {
        note.push_str(&format!(
            "\n## Section {section}\n\nrepeatword body {section}\n"
        ));
    }
    fx.write("repeat.md", note.as_bytes());
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["wiki", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("created  repeat.md  page wiki/documents/repeat, 25 passage(s), 25 embedded"),
        "{}",
        run.stdout
    );
    for (limit, expected) in [("", 20), ("--limit 5", 5), ("--limit 1", 1)] {
        let mut args = vec!["wiki", "search", "repeatword"];
        if !limit.is_empty() {
            args.extend(limit.split_whitespace());
        }
        let run = fx.wiki(&[], &args);
        assert!(run.ok(), "{}", run.report());
        assert!(
            run.stdout
                .contains(&format!("{expected} document passage(s) for 'repeatword':")),
            "{}",
            run.stdout
        );
        assert_eq!(page_lines(&run.stdout).len(), expected, "{}", run.stdout);
    }
}

#[test]
fn search_applies_the_threshold_and_defaults_to_zero_point_three() {
    let fx = DocFixture::new("docsearch-threshold");
    fx.write(
        "zero.md",
        b"# Zero\n\n## A\n\nfirst passage text\n\n## B\n\nsecond passage text\n",
    );
    let passage_vector = unit(&[1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
    let query_vector = unit(&[0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
    let server = FakeServer::with_responder(move |text| {
        if text == "zzqwff" {
            query_vector.clone()
        } else {
            passage_vector.clone()
        }
    });
    let note = fx.docs.join("zero.md").to_str().expect("note").to_string();
    let mut env = server.env();
    env.extend([
        ("CAIRN_DB", fx.db.clone()),
        ("CAIRN_KNOWLEDGE", fx.knowledge.clone()),
    ]);
    let import_args = ["wiki", "import", &note];
    let run = run_cairn(&fx.home, Some(&fx.ws), &env, &import_args, None);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains("2 passage(s), 2 embedded"),
        "{}",
        run.stdout
    );
    for threshold in ["", "--threshold 0.3", "--threshold 1"] {
        let mut args: Vec<&str> = vec!["wiki", "search", "zzqwff"];
        args.extend(threshold.split_whitespace());
        let run = run_cairn(&fx.home, Some(&fx.ws), &env, &args, None);
        assert!(run.ok(), "{}", run.report());
        assert!(
            run.stdout
                .contains("No document passages matching 'zzqwff'."),
            "{}",
            run.stdout
        );
    }
    let args = ["wiki", "search", "zzqwff", "--threshold", "0"];
    let run = run_cairn(&fx.home, Some(&fx.ws), &env, &args, None);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains("2 document passage(s) for 'zzqwff':"),
        "{}",
        run.stdout
    );
    let hits = hit_lines(&run.stdout);
    assert_eq!(
        hits,
        vec!["  [semantic] Zero > A", "  [semantic] Zero > B"],
        "{}",
        run.stdout
    );
}

#[test]
fn search_finds_a_passage_by_meaning_with_no_shared_word() {
    let fx = DocFixture::new("docsearch-meaning");
    fx.write(
        "house.md",
        b"# House\n\n## Night sounds\n\nThe radiator hisses at night.\n\n## Plumbing\n\nThe tap drips into the sink.\n\n## Garden\n\nThe hedge needs trimming soon.\n",
    );
    let query_vector = unit(&[1.0, 0.2, 0.1, 0.0, 0.0, 0.0, 0.0, 0.0]);
    let radiator_vector = unit(&[0.5, 1.0, 0.1, 0.0, 0.0, 0.0, 0.0, 0.0]);
    let far_vector = unit(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0]);
    let server = FakeServer::with_responder(move |text| {
        if text == "heating noise" {
            query_vector.clone()
        } else if text.contains("radiator") {
            radiator_vector.clone()
        } else {
            far_vector.clone()
        }
    });
    let note = fx.docs.join("house.md").to_str().expect("note").to_string();
    let mut env = server.env();
    env.extend([
        ("CAIRN_DB", fx.db.clone()),
        ("CAIRN_KNOWLEDGE", fx.knowledge.clone()),
    ]);
    let import_args = ["wiki", "import", &note];
    let run = run_cairn(&fx.home, Some(&fx.ws), &env, &import_args, None);
    assert!(run.ok(), "{}", run.report());
    let args = ["wiki", "search", "heating noise"];
    let run = run_cairn(&fx.home, Some(&fx.ws), &env, &args, None);
    assert!(run.ok(), "{}", run.report());
    assert_eq!(
        hit_lines(&run.stdout),
        vec!["  [semantic] House > Night sounds"],
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains("page: wiki/documents/house"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains("The radiator hisses at night."),
        "{}",
        run.stdout
    );
    let args = ["wiki", "search", "heating noise", "--threshold", "0.8"];
    let run = run_cairn(&fx.home, Some(&fx.ws), &env, &args, None);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("No document passages matching 'heating noise'."),
        "{}",
        run.stdout
    );
}

#[test]
fn search_fuses_meaning_and_keyword_rankings() {
    let fx = DocFixture::new("docsearch-fusion");
    fx.write(
        "doc.md",
        b"# Doc\n\n## First\n\nalpha here\n\n## Second\n\nbeta alpha both\n\n## Third\n\ngamma only\n",
    );
    let query_vector = unit(&[0.9, 0.1, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
    let first_vector = unit(&[1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
    let third_vector = unit(&[0.8, 0.6, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
    let second_vector = unit(&[0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
    let server = FakeServer::with_responder(move |text| {
        if text == "alpha beta" {
            query_vector.clone()
        } else if text.contains("First") {
            first_vector.clone()
        } else if text.contains("Third") {
            third_vector.clone()
        } else {
            second_vector.clone()
        }
    });
    let note = fx.docs.join("doc.md").to_str().expect("note").to_string();
    let mut env = server.env();
    env.extend([
        ("CAIRN_DB", fx.db.clone()),
        ("CAIRN_KNOWLEDGE", fx.knowledge.clone()),
    ]);
    let import_args = ["wiki", "import", &note];
    let run = run_cairn(&fx.home, Some(&fx.ws), &env, &import_args, None);
    assert!(run.ok(), "{}", run.report());
    let args = ["wiki", "search", "alpha beta"];
    let run = run_cairn(&fx.home, Some(&fx.ws), &env, &args, None);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("3 document passage(s) for 'alpha beta':"),
        "{}",
        run.stdout
    );
    assert_eq!(
        hit_lines(&run.stdout),
        vec![
            "  [semantic] Doc > First",
            "  [lexical] Doc > Second",
            "  [semantic] Doc > Third",
        ],
        "{}",
        run.stdout
    );
}

#[test]
fn search_breaks_ties_by_page_id_and_passage_order() {
    let fx = DocFixture::new("docsearch-ties");
    fx.write(
        "aa.md",
        b"# AA\n\n## Shared\n\nshared word here\n\n## Again\n\nshared word here\n",
    );
    fx.write("bb.md", b"# BB\n\n## Shared\n\nshared word here\n");
    let docs = fx.docs.to_str().expect("docs");
    let no_backend = no_backend_env();
    let run = fx.wiki(&no_backend, &["wiki", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    let mut first: Option<String> = None;
    for _ in 0..3 {
        let run = fx.wiki(&[], &["wiki", "search", "shared"]);
        assert!(run.ok(), "{}", run.report());
        assert_eq!(
            page_lines(&run.stdout),
            vec![
                "wiki/documents/aa",
                "wiki/documents/aa",
                "wiki/documents/bb",
            ],
            "{}",
            run.stdout
        );
        let again = run.stdout.clone();
        match &first {
            Some(seen) => assert_eq!(seen, &again, "{}", run.stdout),
            None => first = Some(again),
        }
    }
}

#[test]
fn search_never_names_a_page_that_no_longer_exists() {
    let fx = DocFixture::new("docsearch-removed");
    fx.write("a.md", b"# A\n\n## One\n\nrareword in a\n");
    fx.write("b.md", b"# B\n\n## One\n\nrareword in b\n");
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["wiki", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    let run = fx.wiki(&[], &["wiki", "remove", "wiki/documents/a"]);
    assert!(run.ok(), "{}", run.report());
    let run = fx.wiki(&[], &["wiki", "search", "rareword"]);
    assert!(run.ok(), "{}", run.report());
    assert_eq!(
        page_lines(&run.stdout),
        vec!["wiki/documents/b"],
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("wiki/documents/a"), "{}", run.stdout);
}

#[test]
fn search_says_when_passages_await_embedding() {
    let fx = DocFixture::new("docsearch-awaiting");
    fx.write(
        "a.md",
        b"# A\n\n## One\n\nawaitword one\n\n## Two\n\nawaitword two\n\n## Three\n\nawaitword three\n",
    );
    fx.write(
        "b.md",
        b"# B\n\n## Four\n\nawaitword four\n\n## Five\n\nawaitword five\n",
    );
    let docs = fx.docs.to_str().expect("docs");
    let no_backend = no_backend_env();
    let run = fx.wiki(&no_backend, &["wiki", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    let run = fx.wiki(&[], &["wiki", "search", "awaitword"]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("5 document passage(s) for 'awaitword':"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains(
            "(5 of 5 passages not embedded -- they match by keyword only; \
             run `cairn wiki import PATH` again with an embedding backend available)",
        ),
        "{}",
        run.stdout
    );
}

#[test]
fn search_says_when_the_backend_is_unavailable() {
    let fx = DocFixture::new("docsearch-no-backend");
    fx.write("note.md", b"# Note\n\n## Part\n\nunavailword body\n");
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["wiki", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    let no_backend = no_backend_env();
    let run = fx.wiki(&no_backend, &["wiki", "search", "unavailword"]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("1 document passage(s) for 'unavailword':"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains("[lexical] Note > Part"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("(embedding backend unavailable -- keyword matches only)"),
        "{}",
        run.stdout
    );
}

#[test]
fn search_says_when_the_store_is_missing_or_unreadable_and_still_prints_pages() {
    let fx = DocFixture::new("docsearch-no-store");
    seeded_page(&fx.knowledge_path());
    fx.write("doc.md", b"# Stored\n\nstored body text\n");
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["wiki", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    let missing = fx.ws.join("missing-store.kg");
    let args = [
        "wiki",
        "search",
        "permeate",
        "--knowledge",
        &fx.knowledge,
        "--db",
        missing.to_str().expect("missing"),
    ];
    let run = run_cairn(&fx.home, Some(&fx.ws), &[] as &[(&str, &str)], &args, None);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains("Overview  (wiki/pages/yarl/overview)"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("Document search is unavailable: this workspace has no store database yet."),
        "{}",
        run.stdout
    );
    assert!(run.stderr.is_empty(), "{}", run.stderr);
    let broken = fx.ws.join("broken-store.kg");
    std::fs::write(&broken, b"this is not a sqlite database at all").expect("broken store");
    let args = [
        "wiki",
        "search",
        "permeate",
        "--knowledge",
        &fx.knowledge,
        "--db",
        broken.to_str().expect("broken"),
    ];
    let run = run_cairn(&fx.home, Some(&fx.ws), &[] as &[(&str, &str)], &args, None);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains("Overview  (wiki/pages/yarl/overview)"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("Document search is unavailable: the store database could not be read ("),
        "{}",
        run.stdout
    );
    assert!(run.stderr.is_empty(), "{}", run.stderr);
}

#[test]
fn search_results_carry_no_as_written_mark_or_redaction_count() {
    let fx = DocFixture::new("docsearch-unmarked");
    let secret = fx.write(
        "secret.md",
        b"# Secret\n\n<private>\nquiet plan text\n</private>\n\nplain commonword here\n",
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
    let masked = fx.write(
        "masked.md",
        b"# Masked\n\ntoken = \"valueredacted0123456789\"\n\nplain commonword there\n",
    );
    let run = fx.wiki(&[], &["wiki", "import", masked.to_str().expect("masked")]);
    assert!(run.ok(), "{}", run.report());
    assert!(run.stdout.contains("redacted"), "{}", run.stdout);
    let run = fx.wiki(&[], &["wiki", "search", "commonword"]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("2 document passage(s) for 'commonword':"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains("page: wiki/documents/secret"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains("page: wiki/documents/masked"),
        "{}",
        run.stdout
    );
    assert!(
        !run.stdout.contains("Imported as written"),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("as written"), "{}", run.stdout);
    assert!(!run.stdout.contains("redacted"), "{}", run.stdout);
}

#[test]
fn search_finds_a_passage_by_a_two_letter_word_and_accented_words() {
    let fx = DocFixture::new("docsearch-unicode");
    let note = "# Notes\n\n## Machine\n\nAI\n\n## Caf\u{e9} list\n\nthe list itself\n\n## Words\n\nna\u{ef}ve approach\n\n## Filler one\n\nregular text only\n\n## Filler two\n\nplain words here\n\n## Filler three\n\nnothing special inside\n";
    fx.write("notes.md", note.as_bytes());
    let docs = fx.docs.to_str().expect("docs");
    let no_backend = no_backend_env();
    let run = fx.wiki(&no_backend, &["wiki", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    for (query, place) in [
        ("AI", "Notes > Machine"),
        ("caf\u{e9}", "Notes > Caf\u{e9} list"),
        ("na\u{ef}ve", "Notes > Words"),
    ] {
        let run = fx.wiki(&[], &["wiki", "search", query]);
        assert!(run.ok(), "{}", run.report());
        assert!(
            run.stdout
                .contains(&format!("1 document passage(s) for '{query}':")),
            "{}",
            run.stdout
        );
        assert_eq!(
            page_lines(&run.stdout),
            vec!["wiki/documents/notes"],
            "{}",
            run.stdout
        );
        assert!(
            run.stdout.contains(&format!("[lexical] {place}")),
            "{}",
            run.stdout
        );
        assert!(
            run.stdout.contains(
                "(6 of 6 passages not embedded -- they match by keyword only; \
                 run `cairn wiki import PATH` again with an embedding backend available)",
            ),
            "{}",
            run.stdout
        );
    }
}

#[test]
fn search_ranks_keyword_matches_by_query_words_in_heading_or_text() {
    let fx = DocFixture::new("docsearch-keywords");
    fx.write(
        "doc.md",
        b"# Doc\n\n## One\n\nalpha beta here\n\n## Two alpha\n\nplain words\n\n## Three\n\nbeta alone\n\n## Four\n\nnothing matching\n",
    );
    let docs = fx.docs.to_str().expect("docs");
    let no_backend = no_backend_env();
    let run = fx.wiki(&no_backend, &["wiki", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    let run = fx.wiki(&[], &["wiki", "search", "alpha beta"]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("3 document passage(s) for 'alpha beta':"),
        "{}",
        run.stdout
    );
    assert_eq!(
        hit_lines(&run.stdout),
        vec![
            "  [lexical] Doc > One",
            "  [lexical] Doc > Two alpha",
            "  [lexical] Doc > Three",
        ],
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("Doc > Four"), "{}", run.stdout);
}
