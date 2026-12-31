// F4
//! Re-import contract: the report and its five counts, dry runs, unchanged
//! documents, the as-written setting, moved folders, collisions and backfill.

mod common;

use common::{DocFixture, FakeServer, borrowed, no_backend_env, run_cairn};
use std::path::Path;

/// A note holding one private block, worth exactly one redaction.
const SECRET_NOTE: &[u8] = b"# Secret\n\n<private>\nplan: topsecretplan\n</private>\n\nbody line\n";

#[test]
fn import_reports_each_file_and_the_five_counts() {
    let fx = DocFixture::new("docrei-counts");
    fx.write("a.md", b"# A\n\nfirst a\n");
    fx.write("b.md", b"# B\n\nfirst b\n");
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    fx.write("a.md", b"# A\n\nsecond a\n");
    fx.write("c.md", b"# C\n\nnew c\n");
    fx.write("d.txt", b"not a document\n");
    let run = fx.wiki(&[], &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    let a = run
        .stdout
        .find("updated  a.md  page wiki/documents/a, 1 passage(s), 1 embedded")
        .expect("a line");
    let b = run
        .stdout
        .find("unchanged  b.md  page wiki/documents/b")
        .expect("b line");
    let c = run
        .stdout
        .find("created  c.md  page wiki/documents/c, 1 passage(s), 1 embedded")
        .expect("c line");
    let d = run
        .stdout
        .find("skipped  d.txt  unsupported file type (.txt)")
        .expect("d line");
    assert!(
        a < b && b < c && c < d,
        "lines out of path order: {}",
        run.stdout
    );
    assert!(
        run.stdout.contains(
            "Imported 4 document(s): 1 created, 1 updated, 1 unchanged, 1 skipped, 0 failed."
        ),
        "{}",
        run.stdout
    );
}

#[test]
fn dry_run_previews_without_writing_a_store() {
    let fx = DocFixture::new("docrei-dry1");
    fx.write("s.md", SECRET_NOTE);
    fx.write("t.md", b"# T\n\nnothing to redact\n");
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["knowledge", "import", docs, "--dry-run"]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains(
            "would create  s.md  page wiki/documents/s, 1 passage(s), 0 embedded, 1 redacted"
        ),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("would create  t.md  page wiki/documents/t, 1 passage(s), 0 embedded"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains(
            "Would redact 1 private block(s) and credential-shaped string(s) in 1 document(s) -- import with --no-redact to store a document as written."
        ),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains(
            "Dry-run: 2 document(s) would be imported: 2 created, 0 updated, 0 unchanged, 0 skipped; nothing was written."
        ),
        "{}",
        run.stdout
    );
    assert!(!Path::new(&fx.db).exists(), "no store may be created");
    let show = fx.wiki(&[], &["knowledge", "show", "wiki/documents/s"]);
    assert_eq!(show.code, Some(1), "{}", show.report());
    assert_eq!(fx.document_pages().pages, 0);
}

#[test]
fn dry_run_previews_update_unchanged_and_skip() {
    let fx = DocFixture::new("docrei-dry2");
    fx.write("a.md", b"# A\n\nold a\n");
    fx.write("b.md", b"# B\n\nb stays\n");
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    fx.write("a.md", b"# A edited\n\nnew a\n");
    fx.write("bad.pdf", b"%PDF-1.4 garbage");
    let run = fx.wiki(&[], &["knowledge", "import", docs, "--dry-run"]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("would update  a.md  page wiki/documents/a, 1 passage(s), 0 embedded"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("would leave unchanged  b.md  page wiki/documents/b"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("would skip  bad.pdf  cannot be converted:"),
        "{}",
        run.stdout
    );
    let show = fx.wiki(&[], &["knowledge", "show", "wiki/documents/a"]);
    assert!(show.ok(), "{}", show.report());
    assert!(show.stdout.contains("old a"), "{}", show.stdout);
    assert!(!show.stdout.contains("new a"), "{}", show.stdout);
    let pages = fx.document_pages();
    assert_eq!((pages.pages, pages.passages), (2, 2));

    let bad_folder = fx.write_ws("only-bad/broken.docx", b"not a zip at all");
    let run = fx.wiki(
        &[],
        &[
            "knowledge",
            "import",
            bad_folder.parent().expect("folder").to_str().expect("path"),
            "--dry-run",
        ],
    );
    assert_eq!(run.code, Some(1), "{}", run.report());
    assert!(
        run.stderr
            .contains("Error: no document could be imported from"),
        "{}",
        run.stderr
    );
    assert!(run.stdout.contains("would skip"), "{}", run.stdout);
}

#[test]
fn dry_run_follows_the_as_written_setting() {
    let fx = DocFixture::new("docrei-dry3");
    fx.write("s.md", SECRET_NOTE);
    fx.write("p.md", b"# P\n\npassword = \"supersecretvalue12345\"\n");
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(
        &[],
        &["knowledge", "import", docs, "--dry-run", "--no-redact"],
    );
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains(
            "would create  s.md  page wiki/documents/s, as written, 1 passage(s), 0 embedded"
        ),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains(
            "would create  p.md  page wiki/documents/p, as written, 1 passage(s), 0 embedded"
        ),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("redacted"), "{}", run.stdout);
    assert!(
        run.stdout.contains(
            "Dry-run: 2 document(s) would be imported: 2 created, 0 updated, 0 unchanged, 0 skipped; nothing was written."
        ),
        "{}",
        run.stdout
    );
    assert!(!Path::new(&fx.db).exists(), "no store may be created");
}

#[test]
fn import_again_leaves_an_unchanged_document_as_it_is() {
    let fx = DocFixture::new("docrei-unchanged");
    fx.write("r1.md", SECRET_NOTE);
    fx.write(
        "r2.md",
        b"# R2\n\n<private>\nother plan\n</private>\n\nbody\n",
    );
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    let first_show = fx.wiki(&[], &["knowledge", "show", "wiki/documents/r1"]);
    let page = fx.page_file("wiki/documents/r1");
    let mtime_before = std::fs::metadata(&page)
        .expect("page meta")
        .modified()
        .expect("mtime");
    let run = fx.wiki(&[], &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("unchanged  r1.md  page wiki/documents/r1\n"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("unchanged  r2.md  page wiki/documents/r2\n"),
        "{}",
        run.stdout
    );
    let mtime_after = std::fs::metadata(&page)
        .expect("page meta")
        .modified()
        .expect("mtime");
    assert_eq!(
        mtime_before, mtime_after,
        "an unchanged page is not rewritten"
    );
    let second_show = fx.wiki(&[], &["knowledge", "show", "wiki/documents/r1"]);
    assert_eq!(first_show.stdout, second_show.stdout);
    assert!(
        first_show.stdout.contains("[REDACTED]"),
        "{}",
        first_show.stdout
    );

    let w1 = fx.write_ws(
        "written/w1.md",
        b"# W1\n\n<private>\nw plan\n</private>\n\nbody\n",
    );
    let _w2 = fx.write_ws(
        "written/w2.md",
        b"# W2\n\n<private>\nw other\n</private>\n\nbody\n",
    );
    let written = w1.parent().expect("written folder").to_str().expect("path");
    let run = fx.wiki(&[], &["knowledge", "import", written, "--no-redact"]);
    assert!(run.ok(), "{}", run.report());
    let run = fx.wiki(&[], &["knowledge", "import", written, "--no-redact"]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("unchanged  w1.md  page wiki/documents/w1\n"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("unchanged  w2.md  page wiki/documents/w2\n"),
        "{}",
        run.stdout
    );
}

#[test]
fn import_again_keeps_an_unchanged_page_record_under_another_setting() {
    let fx = DocFixture::new("docrei-record");
    let r1 = fx.write("r1.md", b"# R1\n\nplain text only\n");
    let r2 = fx.write("r2.md", b"# R2\n\nplain text too\n");
    let run = fx.wiki(&[], &["knowledge", "import", r1.to_str().expect("r1")]);
    assert!(run.ok(), "{}", run.report());
    let run = fx.wiki(
        &[],
        &[
            "knowledge",
            "import",
            r2.to_str().expect("r2"),
            "--no-redact",
        ],
    );
    assert!(run.ok(), "{}", run.report());
    let run = fx.wiki(
        &[],
        &[
            "knowledge",
            "import",
            r1.to_str().expect("r1"),
            "--no-redact",
        ],
    );
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("unchanged  r1.md  page wiki/documents/r1\n"),
        "{}",
        run.stdout
    );
    let show = fx.wiki(&[], &["knowledge", "show", "wiki/documents/r1"]);
    assert!(
        !show.stdout.contains("Imported as written"),
        "{}",
        show.stdout
    );
    let run = fx.wiki(&[], &["knowledge", "import", r2.to_str().expect("r2")]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("unchanged  r2.md  page wiki/documents/r2\n"),
        "{}",
        run.stdout
    );
    let show = fx.wiki(&[], &["knowledge", "show", "wiki/documents/r2"]);
    assert!(
        show.stdout.contains("Imported as written (--no-redact): private blocks and credential-shaped strings are not redacted."),
        "{}",
        show.stdout
    );
    assert_eq!(fx.document_pages().as_written, 1);
}

#[test]
fn import_again_recognises_a_moved_folder() {
    let fx = DocFixture::new("docrei-moved");
    fx.write("note.md", b"# Note\n\nbody\n");
    fx.write("sub/inner.md", b"# Inner\n\nbody\n");
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    let moved = fx.ws.join("docs-moved");
    std::fs::rename(&fx.docs, &moved).expect("move folder");
    let moved_str = moved.to_str().expect("moved path");
    let run = fx.wiki(&[], &["knowledge", "import", moved_str]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("unchanged  note.md  page wiki/documents/note, now at "),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("unchanged  sub/inner.md  page wiki/documents/sub/inner, now at "),
        "{}",
        run.stdout
    );
    let pages = fx.document_pages();
    assert_eq!((pages.pages, pages.passages), (2, 2));
    let show = fx.wiki(&[], &["knowledge", "show", "wiki/documents/note"]);
    assert!(show.ok(), "{}", show.report());
    let source = show
        .stdout
        .lines()
        .find(|line| line.starts_with("Source: "))
        .expect("source line");
    assert!(source.contains("docs-moved"), "{}", show.stdout);
}

#[test]
fn import_again_gives_a_changed_page_the_text_and_record_of_the_new_setting() {
    let fx = DocFixture::new("docrei-switch");
    let p1 = fx.write("p1.md", SECRET_NOTE);
    let run = fx.wiki(&[], &["knowledge", "import", p1.to_str().expect("p1")]);
    assert!(run.ok(), "{}", run.report());
    let run = fx.wiki(
        &[],
        &[
            "knowledge",
            "import",
            p1.to_str().expect("p1"),
            "--no-redact",
        ],
    );
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains(
            "updated  p1.md  page wiki/documents/p1, as written, 1 passage(s), 1 embedded"
        ),
        "{}",
        run.stdout
    );
    let show = fx.wiki(&[], &["knowledge", "show", "wiki/documents/p1"]);
    assert!(show.ok(), "{}", show.report());
    assert!(show.stdout.contains("topsecretplan"), "{}", show.stdout);
    assert!(
        show.stdout
            .contains("Imported as written (--no-redact): private blocks and credential-shaped strings are not redacted."),
        "{}",
        show.stdout
    );

    let p2 = fx.write("p2.md", b"# P2\n\n<private>\np2 plan\n</private>\n\nbody\n");
    let run = fx.wiki(
        &[],
        &[
            "knowledge",
            "import",
            p2.to_str().expect("p2"),
            "--no-redact",
        ],
    );
    assert!(run.ok(), "{}", run.report());
    let run = fx.wiki(&[], &["knowledge", "import", p2.to_str().expect("p2")]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains(
            "updated  p2.md  page wiki/documents/p2, 1 passage(s), 1 embedded, 1 redacted"
        ),
        "{}",
        run.stdout
    );
    let show = fx.wiki(&[], &["knowledge", "show", "wiki/documents/p2"]);
    assert!(show.ok(), "{}", show.report());
    assert!(show.stdout.contains("[REDACTED]"), "{}", show.stdout);
    assert!(!show.stdout.contains("p2 plan"), "{}", show.stdout);
    assert!(
        !show.stdout.contains("Imported as written"),
        "{}",
        show.stdout
    );
    assert_eq!(
        fx.document_pages().as_written,
        1,
        "p1 keeps its as-written record"
    );
}

#[test]
fn import_skips_a_file_colliding_with_a_page_from_another_location() {
    let fx = DocFixture::new("docrei-collide");
    fx.write("keep.md", b"# Keep\n\nstays\n");
    fx.write("edit.md", b"# Edit\n\noriginal\n");
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    let moved = fx.ws.join("docs-elsewhere");
    std::fs::rename(&fx.docs, &moved).expect("move folder");
    let edit_path = moved.join("edit.md");
    std::fs::write(&edit_path, b"# Edit\n\nchanged elsewhere\n").expect("edit moved file");
    let run = fx.wiki(
        &[],
        &["knowledge", "import", moved.to_str().expect("moved")],
    );
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("unchanged  keep.md  page wiki/documents/keep"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("skipped  edit.md  page id wiki/documents/edit is already imported from"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("remove it first with cairn knowledge remove wiki/documents/edit"),
        "{}",
        run.stdout
    );
    let show = fx.wiki(&[], &["knowledge", "show", "wiki/documents/edit"]);
    assert!(show.ok(), "{}", show.report());
    assert!(show.stdout.contains("original"), "{}", show.stdout);
    let remove = fx.wiki(&[], &["knowledge", "remove", "wiki/documents/edit"]);
    assert!(remove.ok(), "{}", remove.report());
    let run = fx.wiki(
        &[],
        &["knowledge", "import", moved.to_str().expect("moved")],
    );
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("created  edit.md  page wiki/documents/edit"),
        "{}",
        run.stdout
    );
}

#[test]
fn import_under_another_setting_skips_only_where_the_text_differs() {
    let fx = DocFixture::new("docrei-setting");
    fx.write("a.md", b"# A\n\nnothing to redact\n");
    fx.write("b.md", b"# B\n\nalso plain\n");
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    let moved = fx.ws.join("docs-plain");
    std::fs::rename(&fx.docs, &moved).expect("move folder");
    let run = fx.wiki(
        &[],
        &[
            "knowledge",
            "import",
            moved.to_str().expect("moved"),
            "--no-redact",
        ],
    );
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("unchanged  a.md  page wiki/documents/a, now at "),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("unchanged  b.md  page wiki/documents/b, now at "),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("skipped  "), "{}", run.stdout);
}

#[test]
fn import_as_written_page_is_redacted_by_a_later_plain_import() {
    let fx = DocFixture::new("docrei-later");
    let secret = fx.write("secret.md", SECRET_NOTE);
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
    let run = fx.wiki(
        &[],
        &["knowledge", "import", secret.to_str().expect("secret")],
    );
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains(
            "updated  secret.md  page wiki/documents/secret, 1 passage(s), 1 embedded, 1 redacted"
        ),
        "{}",
        run.stdout
    );
    let show = fx.wiki(&[], &["knowledge", "show", "wiki/documents/secret"]);
    assert!(show.ok(), "{}", show.report());
    assert!(show.stdout.contains("[REDACTED]"), "{}", show.stdout);
    assert!(!show.stdout.contains("topsecretplan"), "{}", show.stdout);
    assert!(
        !show.stdout.contains("Imported as written"),
        "{}",
        show.stdout
    );
    assert_eq!(fx.document_pages().as_written, 0);
}

#[test]
fn import_again_embeds_passages_that_lack_vectors() {
    let fx = DocFixture::new("docrei-backfill");
    fx.write("a.md", b"# A\n\none a\n\n## S\none b\n");
    fx.write("b.md", b"# B\n\ntwo a\n");
    let docs = fx.docs.to_str().expect("docs");
    let env = no_backend_env();
    let run = fx.wiki(&env, &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("created  a.md  page wiki/documents/a, 2 passage(s), 0 embedded"),
        "{}",
        run.stdout
    );
    let run = fx.wiki(&[], &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("unchanged  a.md  page wiki/documents/a, 2 passage(s) embedded"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("unchanged  b.md  page wiki/documents/b, 1 passage(s) embedded"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains("Embedded 3 passage(s)."),
        "{}",
        run.stdout
    );
    assert_eq!(fx.document_pages().awaiting, 0);
}

#[test]
fn import_again_updates_a_changed_document_in_place() {
    let fx = DocFixture::new("docrei-update-place");
    let note = fx.write(
        "note.md",
        b"# Old Title\n\nintro line\n\n## Keep\n\nkept body\n\n## Drop\n\ndroppedbody here\n",
    );
    let run = fx.wiki(&[], &["knowledge", "import", note.to_str().expect("note")]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("created  note.md  page wiki/documents/note, 3 passage(s), 3 embedded"),
        "{}",
        run.stdout
    );
    std::fs::write(
        &note,
        b"# New Title\n\nintro line\n\n## Keep\n\nkept body\n\n## Added\n\nfreshbody here\n",
    )
    .expect("rewrite note");
    let run = fx.wiki(&[], &["knowledge", "import", note.to_str().expect("note")]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("updated  note.md  page wiki/documents/note, 3 passage(s), 3 embedded"),
        "{}",
        run.stdout
    );
    let run = fx.wiki(&[], &["knowledge", "show", "wiki/documents/note"]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.starts_with("New Title\nSource: "),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains("Contents:\n- Keep\n- Added"),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("Drop"), "{}", run.stdout);
    let answer = fx.search_docs(&[], "freshbody", &[]);
    assert_eq!(
        answer.passages("page_id"),
        vec!["wiki/documents/note"],
        "{}",
        answer.run.stdout
    );
    let answer = fx.search_docs(&no_backend_env(), "droppedbody", &[]);
    assert!(answer.passages("id").is_empty(), "{}", answer.run.stdout);
    let pages = fx.document_pages();
    assert_eq!((pages.pages, pages.passages, pages.awaiting), (1, 3, 0));
}

#[test]
fn import_never_deletes_the_page_of_a_file_that_is_gone() {
    let fx = DocFixture::new("docrei-file-gone");
    fx.write("kept.md", b"# Kept\n\nkeptmarker body\n");
    fx.write("first.md", b"# First\n\nfirstmarker body\n");
    fx.write("second.md", b"# Second\n\nsecondmarker body\n");
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    std::fs::remove_file(fx.docs.join("first.md")).expect("remove first");
    std::fs::remove_file(fx.docs.join("second.md")).expect("remove second");
    let run = fx.wiki(&[], &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains(
            "Imported 1 document(s): 0 created, 0 updated, 1 unchanged, 0 skipped, 0 failed."
        ),
        "{}",
        run.stdout
    );
    for word in ["deleted", "removed"] {
        assert!(!run.stdout.contains(word), "{word}: {}", run.stdout);
    }
    let pages = fx.document_pages();
    assert_eq!((pages.pages, pages.passages, pages.awaiting), (3, 3, 0));
    for (id, marker) in [
        ("wiki/documents/first", "firstmarker"),
        ("wiki/documents/second", "secondmarker"),
    ] {
        let run = fx.wiki(&[], &["knowledge", "show", id]);
        assert!(run.ok(), "{}", run.report());
        let answer = fx.search_docs(&[], marker, &[]);
        assert_eq!(
            answer.passages("page_id"),
            vec![id],
            "{}",
            answer.run.stdout
        );
    }
}

#[test]
fn import_again_embeds_passages_left_awaiting_by_a_new_model() {
    let fx = DocFixture::new("docrei-new-model");
    fx.write(
        "a.md",
        b"# A\n\n## One\n\nmodelswap one\n\n## Two\n\nmodelswap two\n\n## Three\n\nmodelswap three\n",
    );
    fx.write(
        "b.md",
        b"# B\n\n## Four\n\nmodelswap four\n\n## Five\n\nmodelswap five\n",
    );
    let docs = fx.docs.to_str().expect("docs");
    let first = FakeServer::spawn();
    let mut env = first.env();
    env.extend([
        ("CAIRN_DB", fx.db.clone()),
        ("CAIRN_KNOWLEDGE", fx.knowledge.clone()),
    ]);
    let import_args = ["knowledge", "import", docs];
    let run = run_cairn(&fx.home, Some(&fx.ws), &env, &import_args, None);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains("Embedded 5 passage(s)."),
        "{}",
        run.stdout
    );
    let second = FakeServer::spawn();
    let mut env = second.env();
    env.extend([
        ("CAIRN_DB", fx.db.clone()),
        ("CAIRN_KNOWLEDGE", fx.knowledge.clone()),
    ]);
    let lacks_vectors = |notes: &[&str]| {
        notes
            .iter()
            .any(|note| note.contains(": no vectors for model "))
    };
    let answer = fx.search_docs(&borrowed(&env), "modelswap", &[]);
    assert_eq!(
        answer.passages("via"),
        vec!["keyword"; 5],
        "{}",
        answer.run.stdout
    );
    assert!(lacks_vectors(&answer.notes()), "{}", answer.run.stdout);
    let run = run_cairn(&fx.home, Some(&fx.ws), &env, &import_args, None);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("unchanged  a.md  page wiki/documents/a, 3 passage(s) embedded"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("unchanged  b.md  page wiki/documents/b, 2 passage(s) embedded"),
        "{}",
        run.stdout
    );
    let answer = fx.search_docs(&borrowed(&env), "modelswap", &[]);
    assert_eq!(
        answer.passages("via"),
        vec!["keyword+vector"; 5],
        "{}",
        answer.run.stdout
    );
    assert!(!lacks_vectors(&answer.notes()), "{}", answer.run.stdout);
    let pages = fx.document_pages_under(&second.model());
    assert_eq!((pages.pages, pages.passages, pages.awaiting), (2, 5, 0));
}

#[test]
fn import_repeated_never_duplicates_a_page_or_a_vector() {
    let fx = DocFixture::new("docrei-repeat");
    fx.write(
        "a.md",
        b"# A\n\n## One\n\nrepeatword alpha\n\n## Two\n\nrepeatword beta\n\n## Three\n\nrepeatword gamma\n",
    );
    fx.write(
        "b.md",
        b"# B\n\n## Four\n\nrepeatword delta\n\n## Five\n\nrepeatword epsilon\n",
    );
    let docs = fx.docs.to_str().expect("docs");
    let no_backend = no_backend_env();
    for round in ["with", "without", "with again"] {
        let env: Vec<(&str, &str)> = if round == "without" {
            no_backend.clone()
        } else {
            Vec::new()
        };
        let run = fx.wiki(&env, &["knowledge", "import", docs]);
        assert!(run.ok(), "{round}: {}", run.report());
        let pages = fx.document_pages();
        assert_eq!((pages.pages, pages.passages), (2, 5), "{round}");
        let conn = rusqlite::Connection::open(&fx.db).expect("open store");
        let (rows, pairs): (i64, i64) = conn
            .query_row(
                "SELECT COUNT(*), COUNT(DISTINCT doc_id || '#' || passage_index || '#' || model) \
                 FROM document_embeddings",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("count");
        assert_eq!(rows, 5, "{round}: one vector per passage, got {rows}");
        assert_eq!(rows, pairs, "{round}: duplicated vector rows");
    }
    for marker in ["alpha", "beta", "gamma", "delta", "epsilon"] {
        let answer = fx.search_docs(&no_backend, marker, &[]);
        assert_eq!(
            answer.passages("id").len(),
            1,
            "{marker}: {}",
            answer.run.stdout
        );
    }
    let pages = fx.document_pages();
    assert_eq!((pages.pages, pages.passages, pages.awaiting), (2, 5, 0));
}

#[test]
fn import_twice_at_once_never_duplicates_a_page_or_a_vector() {
    let fx = DocFixture::new("docrei-concurrent");
    fx.write("a.md", b"# A\n\nparallelword alpha\n");
    fx.write("b.md", b"# B\n\nparallelword beta\n");
    let docs = fx.docs.to_str().expect("docs").to_string();
    let knowledge = fx.knowledge.clone();
    let db = fx.db.clone();
    let home = fx.home.clone();
    let ws = fx.ws.clone();
    let first = std::thread::spawn(move || {
        run_cairn(
            &home,
            Some(&ws),
            &[] as &[(&str, &str)],
            &[
                "knowledge",
                "import",
                &docs,
                "--db",
                &db,
                "--knowledge",
                &knowledge,
            ],
            None,
        )
    });
    let home = fx.home.clone();
    let ws = fx.ws.clone();
    let docs = fx.docs.to_str().expect("docs").to_string();
    let knowledge = fx.knowledge.clone();
    let db = fx.db.clone();
    let second = std::thread::spawn(move || {
        run_cairn(
            &home,
            Some(&ws),
            &[] as &[(&str, &str)],
            &[
                "knowledge",
                "import",
                &docs,
                "--db",
                &db,
                "--knowledge",
                &knowledge,
            ],
            None,
        )
    });
    let one = first.join().expect("first thread");
    let two = second.join().expect("second thread");
    assert!(one.ok() || two.ok(), "{} / {}", one.report(), two.report());
    let pages = fx.document_pages();
    assert_eq!((pages.pages, pages.passages, pages.awaiting), (2, 2, 0));
    let conn = rusqlite::Connection::open(&fx.db).expect("open store");
    let (rows, pairs): (i64, i64) = conn
        .query_row(
            "SELECT COUNT(*), COUNT(DISTINCT doc_id || '#' || passage_index || '#' || model) \
             FROM document_embeddings",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("count");
    assert_eq!(rows, 2, "one vector per passage, got {rows}");
    assert_eq!(rows, pairs, "duplicated vector rows");
    for (id, marker) in [("wiki/documents/a", "alpha"), ("wiki/documents/b", "beta")] {
        let show = fx.wiki(&[], &["knowledge", "show", id]);
        assert!(show.ok(), "{}", show.report());
        assert!(show.stdout.contains(marker), "{}", show.stdout);
        let answer = fx.search_docs(&[], marker, &[]);
        assert_eq!(
            answer.passages("page_id"),
            vec![id],
            "{}",
            answer.run.stdout
        );
    }
}

#[test]
fn knowledge_import_is_the_one_page_import() {
    let fx = DocFixture::new("docrei-one-import");
    fx.write("rule.md", b"# Payment rule\n\nfirst wording\n");
    let docs = fx.docs.to_str().expect("docs");
    let succeeds = |args: &[&str]| {
        let run = fx.wiki(&[], args);
        assert!(run.ok(), "{args:?}: {}", run.report());
        run.stdout
    };
    let show = |id: &str| succeeds(&["knowledge", "show", id]);
    let list = || succeeds(&["knowledge", "list"]);
    succeeds(&["knowledge", "import", docs, "--type", "spec"]);
    fx.write(
        "rule.md",
        b"# Payment rule\n\nsecond wording, see wiki/documents/secret\n",
    );
    fx.write("secret.md", SECRET_NOTE);

    let preview = succeeds(&["knowledge", "import", docs, "--dry-run"]);
    assert!(preview.contains("nothing was written."), "{preview}");
    assert_eq!(list(), "  [active] Rule  (knowledge/spec/rule-docs)\n");
    assert!(show("knowledge/spec/rule-docs").contains("first wording"));

    let imported = succeeds(&["knowledge", "import", docs]);
    assert!(imported.contains("\nLinks: "), "{imported}");
    assert!(
        imported.contains("updated  rule.md  document knowledge/spec/rule-docs"),
        "{imported}"
    );
    assert!(show("knowledge/spec/rule-docs").contains("second wording"));
    let secret = show("wiki/documents/secret");
    assert!(secret.contains("[REDACTED]"), "{secret}");
    assert!(!secret.contains("topsecretplan"), "{secret}");
    let entries = list();
    assert_eq!(entries.lines().count(), 2, "{entries}");

    let again = succeeds(&["knowledge", "import", docs]);
    assert!(
        again.contains("unchanged  secret.md  page wiki/documents/secret"),
        "{again}"
    );
    assert_eq!(list(), entries);

    succeeds(&["knowledge", "import", docs, "--no-redact"]);
    assert!(show("wiki/documents/secret").contains("topsecretplan"));

    fx.write_ws("drafts/ledger.md", b"# Ledger spec\n\nposting rules\n");
    fx.write_ws(
        "notes/pending.md",
        b"---\nstatus: draft\n---\n# Pending spec\n\nstill open\n",
    );
    fx.write_ws("one.md", b"# Single spec\n\none file\n");
    let outbox = fx.ws.join("outbox");
    let staged = [
        "knowledge",
        "import",
        "--staged",
        "--dir",
        "drafts",
        "--dir",
        "notes",
        "--file",
        "one.md",
        "--include-drafts",
        "--outbox",
        outbox.to_str().expect("outbox"),
    ];
    let preview = succeeds(&staged);
    assert!(
        preview.contains("Staged 3 document(s), skipped 0."),
        "{preview}"
    );
    assert!(preview.contains("Outbox: "), "{preview}");
    assert!(outbox.is_dir());
    assert_eq!(list().lines().count(), 2);
    let written = succeeds(&[&staged[..], &["--ingest"]].concat());
    assert!(
        written.contains("Wrote 3 document(s) to the store"),
        "{written}"
    );
    assert_eq!(list().lines().count(), 5, "{}", list());
}
