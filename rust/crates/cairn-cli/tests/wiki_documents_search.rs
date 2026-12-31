// F4
//! Document passage search through `cairn search --scope docs`: fusion, ties,
//! limit and threshold, the keyword-only notes, and no generated page beside
//! passages (FR-011, FR-012, FR-013, FR-024, FR-032).

mod common;

use common::{DocFixture, FakeServer, borrowed, no_backend_env, run_cairn, unit};

/// A promoted generated page mentioning `permeate`.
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
fn search_lists_document_passages_and_no_generated_page() {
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
    let run = fx.wiki(&[], &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    let answer = fx.search_docs(&[], "permeate", &[]);
    assert!(
        answer.hits().iter().all(|hit| hit["source"] == "passage"),
        "{}",
        answer.run.stdout
    );
    let mut titles = answer.passages("title");
    titles.sort();
    assert_eq!(
        titles,
        vec!["Doc Title", "Doc Title \u{203a} Wide"],
        "{}",
        answer.run.stdout
    );
    assert_eq!(
        answer.passages("page_id"),
        vec!["wiki/documents/doc"; 2],
        "{}",
        answer.run.stdout
    );
    let wide = answer
        .hits()
        .iter()
        .find(|hit| hit["heading_path"] == "Wide")
        .expect("wide passage");
    let excerpt = wide["excerpt"].as_str().expect("excerpt");
    assert!(excerpt.ends_with('\u{2026}'), "{}", answer.run.stdout);
    assert!(excerpt.chars().count() <= 201, "{}", answer.run.stdout);
    let answer = fx.search_docs(&[], "widekeeper", &[]);
    assert!(
        answer.hits().iter().all(|hit| hit["source"] == "passage"),
        "{}",
        answer.run.stdout
    );
    assert_eq!(
        answer.passages("title"),
        vec!["Doc Title \u{203a} Wide"],
        "{}",
        answer.run.stdout
    );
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
    let run = fx.wiki(&[], &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("created  repeat.md  page wiki/documents/repeat, 25 passage(s), 25 embedded"),
        "{}",
        run.stdout
    );
    for (flags, expected) in [
        (&[][..], 20),
        (&["--limit", "5"][..], 5),
        (&["--limit", "1"][..], 1),
    ] {
        let answer = fx.search_docs(&[], "repeatword", flags);
        assert_eq!(answer.hits().len(), expected, "{}", answer.run.stdout);
        assert_eq!(
            answer.passages("page_id").len(),
            expected,
            "{}",
            answer.run.stdout
        );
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
    let import_args = ["knowledge", "import", &note];
    let run = run_cairn(&fx.home, Some(&fx.ws), &env, &import_args, None);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains("2 passage(s), 2 embedded"),
        "{}",
        run.stdout
    );
    let env = borrowed(&env);
    for flags in [
        &[][..],
        &["--threshold", "0.3"][..],
        &["--threshold", "1"][..],
    ] {
        let answer = fx.search_docs(&env, "zzqwff", flags);
        assert!(answer.hits().is_empty(), "{}", answer.run.stdout);
    }
    let answer = fx.search_docs(&env, "zzqwff", &["--threshold", "0"]);
    assert_eq!(
        answer.passages("title"),
        vec!["Zero \u{203a} A", "Zero \u{203a} B"],
        "{}",
        answer.run.stdout
    );
    assert_eq!(
        answer.passages("via"),
        vec!["vector", "vector"],
        "{}",
        answer.run.stdout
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
    let import_args = ["knowledge", "import", &note];
    let run = run_cairn(&fx.home, Some(&fx.ws), &env, &import_args, None);
    assert!(run.ok(), "{}", run.report());
    let env = borrowed(&env);
    let answer = fx.search_docs(&env, "heating noise", &[]);
    assert_eq!(
        answer.passages("title"),
        vec!["House \u{203a} Night sounds"],
        "{}",
        answer.run.stdout
    );
    assert_eq!(
        answer.passages("via"),
        vec!["vector"],
        "{}",
        answer.run.stdout
    );
    assert_eq!(
        answer.passages("page_id"),
        vec!["wiki/documents/house"],
        "{}",
        answer.run.stdout
    );
    assert_eq!(
        answer.passages("excerpt"),
        vec!["The radiator hisses at night."],
        "{}",
        answer.run.stdout
    );
    let answer = fx.search_docs(&env, "heating noise", &["--threshold", "0.8"]);
    assert!(answer.hits().is_empty(), "{}", answer.run.stdout);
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
    let import_args = ["knowledge", "import", &note];
    let run = run_cairn(&fx.home, Some(&fx.ws), &env, &import_args, None);
    assert!(run.ok(), "{}", run.report());
    let answer = fx.search_docs(&borrowed(&env), "alpha beta", &[]);
    assert_eq!(
        answer.passages("title"),
        vec![
            "Doc \u{203a} First",
            "Doc \u{203a} Second",
            "Doc \u{203a} Third"
        ],
        "{}",
        answer.run.stdout
    );
    assert_eq!(
        answer.passages("via"),
        vec!["keyword+vector", "keyword", "vector"],
        "{}",
        answer.run.stdout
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
    let run = fx.wiki(&no_backend, &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    let mut first: Option<String> = None;
    for _ in 0..3 {
        let answer = fx.search_docs(&[], "shared", &[]);
        assert_eq!(
            answer.passages("id"),
            vec![
                "doc:wiki/documents/aa#0",
                "doc:wiki/documents/aa#1",
                "doc:wiki/documents/bb#0",
            ],
            "{}",
            answer.run.stdout
        );
        match &first {
            Some(seen) => assert_eq!(seen, &answer.run.stdout),
            None => first = Some(answer.run.stdout),
        }
    }
}

#[test]
fn search_never_names_a_page_that_no_longer_exists() {
    let fx = DocFixture::new("docsearch-removed");
    fx.write("a.md", b"# A\n\n## One\n\nrareword in a\n");
    fx.write("b.md", b"# B\n\n## One\n\nrareword in b\n");
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    let run = fx.wiki(&[], &["knowledge", "remove", "wiki/documents/a"]);
    assert!(run.ok(), "{}", run.report());
    let answer = fx.search_docs(&[], "rareword", &[]);
    assert_eq!(
        answer.passages("page_id"),
        vec!["wiki/documents/b"],
        "{}",
        answer.run.stdout
    );
    assert!(
        !answer.run.stdout.contains("wiki/documents/a"),
        "{}",
        answer.run.stdout
    );
}

/// True when the notes say the ranking was keyword only because `reason`.
fn keyword_only_because(notes: &[&str], reason: &str) -> bool {
    notes.iter().any(|note| {
        note.starts_with("vector ranking unavailable (backend ")
            && note.contains(reason)
            && note.ends_with("); results are keyword only.")
    })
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
    let run = fx.wiki(&no_backend, &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    let answer = fx.search_docs(&[], "awaitword", &[]);
    assert_eq!(
        answer.passages("via"),
        vec!["keyword"; 5],
        "{}",
        answer.run.stdout
    );
    assert!(
        keyword_only_because(&answer.notes(), ": no vectors for model "),
        "{}",
        answer.run.stdout
    );
}

#[test]
fn search_says_when_the_backend_is_unavailable() {
    let fx = DocFixture::new("docsearch-no-backend");
    fx.write("note.md", b"# Note\n\n## Part\n\nunavailword body\n");
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    let answer = fx.search_docs(&no_backend_env(), "unavailword", &[]);
    assert_eq!(
        answer.passages("title"),
        vec!["Note \u{203a} Part"],
        "{}",
        answer.run.stdout
    );
    assert_eq!(
        answer.passages("via"),
        vec!["keyword"],
        "{}",
        answer.run.stdout
    );
    assert!(
        keyword_only_because(&answer.notes(), "backend server: "),
        "{}",
        answer.run.stdout
    );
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
            "knowledge",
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
    let run = fx.wiki(
        &[],
        &["knowledge", "import", masked.to_str().expect("masked")],
    );
    assert!(run.ok(), "{}", run.report());
    assert!(run.stdout.contains("redacted"), "{}", run.stdout);
    let answer = fx.search_docs(&[], "commonword", &[]);
    let mut pages = answer.passages("page_id");
    pages.sort();
    assert_eq!(
        pages,
        vec!["wiki/documents/masked", "wiki/documents/secret"],
        "{}",
        answer.run.stdout
    );
    assert!(
        !answer.run.stdout.contains("as written"),
        "{}",
        answer.run.stdout
    );
    assert!(
        !answer.run.stdout.contains("redacted"),
        "{}",
        answer.run.stdout
    );
}

#[test]
fn search_finds_a_passage_by_a_two_letter_word_and_accented_words() {
    let fx = DocFixture::new("docsearch-unicode");
    let note = "# Notes\n\n## Machine\n\nAI\n\n## Caf\u{e9} list\n\nthe list itself\n\n## Words\n\nna\u{ef}ve approach\n\n## Filler one\n\nregular text only\n\n## Filler two\n\nplain words here\n\n## Filler three\n\nnothing special inside\n";
    fx.write("notes.md", note.as_bytes());
    let docs = fx.docs.to_str().expect("docs");
    let no_backend = no_backend_env();
    let run = fx.wiki(&no_backend, &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    for (query, place) in [
        ("AI", "Notes \u{203a} Machine"),
        ("caf\u{e9}", "Notes \u{203a} Caf\u{e9} list"),
        ("na\u{ef}ve", "Notes \u{203a} Words"),
    ] {
        let answer = fx.search_docs(&[], query, &[]);
        assert_eq!(
            answer.passages("title"),
            vec![place],
            "{}",
            answer.run.stdout
        );
        assert_eq!(
            answer.passages("page_id"),
            vec!["wiki/documents/notes"],
            "{}",
            answer.run.stdout
        );
        assert_eq!(
            answer.passages("via"),
            vec!["keyword"],
            "{}",
            answer.run.stdout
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
    let run = fx.wiki(&no_backend, &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    let answer = fx.search_docs(&[], "alpha beta", &[]);
    assert_eq!(
        answer.passages("title"),
        vec![
            "Doc \u{203a} One",
            "Doc \u{203a} Two alpha",
            "Doc \u{203a} Three"
        ],
        "{}",
        answer.run.stdout
    );
    assert_eq!(
        answer.passages("via"),
        vec!["keyword"; 3],
        "{}",
        answer.run.stdout
    );
}
