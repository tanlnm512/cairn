// F4
//! Document import contract: walking, ids, titles, redaction counts, skip
//! reasons, exit codes and backend degradation of `cairn wiki import`.

mod common;

use common::{DocFixture, FakeServer, hit_lines, no_backend_env, run_cairn, unit};
use std::path::Path;

/// The full-text note with a heading and one section under it.
const NOTE: &str = "# First Heading\n\nintro line\n\n## Section A\nalpha text\n";

#[test]
fn import_walks_subfolders_in_any_extension_case() {
    let fx = DocFixture::new("docimp-walk");
    fx.write("top.md", b"# Top\n\ntop body\n");
    fx.write("deep/nested/inner.md", b"# Inner\n\ninner body\n");
    fx.copy_fixture("REPORT.PDF", "gateway.pdf");
    fx.copy_fixture("guide.Docx", "sample.docx");
    fx.write("photo.png", b"not a document");
    fx.write("table.csv", b"a,b\n");
    let run = fx.wiki(&[], &["wiki", "import", fx.docs.to_str().expect("docs")]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("created  top.md  page wiki/documents/top, 1 passage(s), 1 embedded"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("created  deep/nested/inner.md  page wiki/documents/deep/nested/inner"),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("REPORT.PDF"), "{}", run.stdout);
    assert!(run.stdout.contains("guide.Docx"), "{}", run.stdout);
    assert!(
        run.stdout
            .contains("skipped  photo.png  unsupported file type (.png)"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("skipped  table.csv  unsupported file type (.csv)"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains(
            "Imported 6 document(s): 4 created, 0 updated, 0 unchanged, 2 skipped, 0 failed."
        ),
        "{}",
        run.stdout
    );
    let status = fx.status();
    assert!(status.ok(), "{}", status.report());
    assert!(
        status.stdout.contains("Document pages: 4  passages="),
        "{}",
        status.stdout
    );
}

#[test]
fn import_skips_hidden_entries_and_symbolic_links_and_accepts_one_file() {
    let fx = DocFixture::new("docimp-hidden");
    fx.write("visible.md", b"# Visible\n\nbody\n");
    fx.write(".hidden.md", b"# Hidden\n\nbody\n");
    fx.write(".hid/nested.md", b"# Nested\n\nbody\n");
    #[cfg(unix)]
    let outside = fx.write_ws("outside.md", b"# Outside\n\nbody\n");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, fx.docs.join("link.md")).expect("symlink");
    let run = fx.wiki(&[], &["wiki", "import", fx.docs.to_str().expect("docs")]);
    assert!(run.ok(), "{}", run.report());
    #[cfg(unix)]
    assert!(
        run.stdout
            .contains("skipped  link.md  symbolic link (not followed)"),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("hidden"), "{}", run.stdout);
    assert!(!run.stdout.contains("nested.md"), "{}", run.stdout);
    #[cfg(unix)]
    assert!(
        run.stdout.contains(
            "Imported 2 document(s): 1 created, 0 updated, 0 unchanged, 1 skipped, 0 failed."
        ),
        "{}",
        run.stdout
    );
    #[cfg(not(unix))]
    assert!(
        run.stdout.contains(
            "Imported 1 document(s): 1 created, 0 updated, 0 unchanged, 0 skipped, 0 failed."
        ),
        "{}",
        run.stdout
    );
    let single = fx.write_ws("single.md", b"# Single\n\nbody\n");
    let run = fx.wiki(&[], &["wiki", "import", single.to_str().expect("single")]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("created  single.md  page wiki/documents/single, 1 passage(s), 1 embedded"),
        "{}",
        run.stdout
    );
}

#[test]
fn import_imports_three_hundred_documents_whole() {
    let fx = DocFixture::new("docimp-300");
    for set in 0..10 {
        for note in 0..30 {
            let body = format!("# Note {set}-{note}\n\nbody {set}-{note}\n");
            fx.write(
                &format!("set{set}/inner{set}/note{note}.md"),
                body.as_bytes(),
            );
        }
    }
    let run = fx.wiki(&[], &["wiki", "import", fx.docs.to_str().expect("docs")]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains(
            "Imported 300 document(s): 300 created, 0 updated, 0 unchanged, 0 skipped, 0 failed."
        ),
        "{}",
        run.stdout
    );
    let status = fx.status();
    assert!(status.ok(), "{}", status.report());
    assert!(
        status
            .stdout
            .contains("Document pages: 300  passages=300  awaiting-embedding=0"),
        "{}",
        status.stdout
    );
}

#[test]
fn import_creates_one_page_per_document_without_indexed_code() {
    let fx = DocFixture::new("docimp-pages");
    fx.write("notes.md", NOTE.as_bytes());
    fx.copy_fixture("report.pdf", "gateway.pdf");
    fx.copy_fixture("manual.docx", "sample.docx");
    let run = fx.wiki(&[], &["wiki", "import", fx.docs.to_str().expect("docs")]);
    assert!(run.ok(), "{}", run.report());
    let status = fx.status();
    assert!(status.ok(), "{}", status.report());
    assert!(
        status.stdout.contains("Document pages: 3  passages="),
        "{}",
        status.stdout
    );
    let show = fx.wiki(&[], &["wiki", "show", "wiki/documents/manual"]);
    assert!(show.ok(), "{}", show.report());
    assert!(
        show.stdout.starts_with("Deployment Guide\n"),
        "{}",
        show.stdout
    );
    assert!(show.stdout.contains("Source: "), "{}", show.stdout);
    assert!(
        show.stdout.contains("Contents:\n- Second section"),
        "{}",
        show.stdout
    );
    assert!(
        show.stdout.contains("Deploy the **gateway** with *care*."),
        "{}",
        show.stdout
    );
}

#[test]
fn import_reports_redactions_per_file_and_in_total() {
    let fx = DocFixture::new("docimp-redact");
    fx.write(
        "secrets.md",
        b"# Secrets\n\n<private>\nplan: topsecretplan\n</private>\n\npassword = \"supersecretvalue12345\"\n\npostgres://admin:hunter2secret@db.example.com/app\n",
    );
    fx.write("clean.md", b"# Clean\n\nnothing here\n");
    let run = fx.wiki(&[], &["wiki", "import", fx.docs.to_str().expect("docs")]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains(
            "created  secrets.md  page wiki/documents/secrets, 1 passage(s), 1 embedded, 3 redacted"
        ),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("created  clean.md  page wiki/documents/clean, 1 passage(s), 1 embedded"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains(
            "Redacted 3 private block(s) and credential-shaped string(s) in 1 document(s) -- import again with --no-redact to store a document as written."
        ),
        "{}",
        run.stdout
    );
    let clean = fx.docs.join("clean.md");
    let run = fx.wiki(&[], &["wiki", "import", clean.to_str().expect("clean")]);
    assert!(run.ok(), "{}", run.report());
    assert!(!run.stdout.contains("Redacted"), "{}", run.stdout);
}

#[test]
fn import_derives_stable_page_ids_from_the_path_under_the_folder() {
    let fx = DocFixture::new("docimp-ids");
    fx.write("My Note.md", b"# My Note\n\nbody\n");
    fx.write("My Sub/Second Note.md", b"# Second Note\n\nbody\n");
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["wiki", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains("page wiki/documents/my-note"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("page wiki/documents/my-sub/second-note"),
        "{}",
        run.stdout
    );
    let single = fx.docs.join("My Note.md");
    let run = fx.wiki(&[], &["wiki", "import", single.to_str().expect("note")]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("My Note.md  page wiki/documents/my-note\n"),
        "{}",
        run.stdout
    );
    let run = fx.wiki(&[], &["wiki", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("unchanged  My Note.md  page wiki/documents/my-note"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("unchanged  My Sub/Second Note.md  page wiki/documents/my-sub/second-note"),
        "{}",
        run.stdout
    );
}

#[test]
fn import_titles_from_first_heading_then_format_title_then_file_name() {
    let fx = DocFixture::new("docimp-titles");
    fx.write("heading note.md", b"# First Heading\n\nbody\n");
    fx.write("plain-note.md", b"just text, no heading\n");
    fx.copy_fixture("titled.docx", "titled.docx");
    fx.copy_fixture("gateway.pdf", "gateway.pdf");
    let run = fx.wiki(&[], &["wiki", "import", fx.docs.to_str().expect("docs")]);
    assert!(run.ok(), "{}", run.report());
    for (page_id, title) in [
        ("wiki/documents/heading-note", "First Heading"),
        ("wiki/documents/plain-note", "plain-note"),
        ("wiki/documents/titled", "Gateway Run Book"),
        ("wiki/documents/gateway", "gateway"),
    ] {
        let show = fx.wiki(&[], &["wiki", "show", page_id]);
        assert!(show.ok(), "{page_id}: {}", show.report());
        let first = show.stdout.lines().next().expect("title line");
        assert_eq!(first, title, "{page_id}: {}", show.stdout);
    }
}

#[test]
fn import_exits_zero_with_skips_and_one_when_nothing_is_imported() {
    let fx = DocFixture::new("docimp-exit");
    fx.write("good.md", b"# Good\n\nbody\n");
    fx.write("pic.png", b"\x89PNG");
    fx.write("broken.pdf", b"%PDF-1.4 garbage");
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["wiki", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    assert!(run.stdout.contains("created  good.md"), "{}", run.stdout);
    assert!(run.stdout.contains("skipped"), "{}", run.stdout);

    let empty = fx.write_ws("empty-docs/keep-me", b"x");
    let folder = empty.parent().expect("empty folder").to_path_buf();
    std::fs::remove_file(empty).expect("empty the folder");
    let run = fx.wiki(&[], &["wiki", "import", folder.to_str().expect("folder")]);
    assert_eq!(run.code, Some(1), "{}", run.report());
    assert!(
        run.stderr.contains(&format!(
            "Error: no document could be imported from {}",
            folder.display()
        )),
        "{}",
        run.stderr
    );

    let missing = fx.ws.join("does-not-exist");
    let run = fx.wiki(&[], &["wiki", "import", missing.to_str().expect("missing")]);
    assert_eq!(run.code, Some(1), "{}", run.report());
    assert!(
        run.stderr
            .contains(&format!("Error: {} does not exist.", missing.display())),
        "{}",
        run.stderr
    );

    let blocked = fx.write_ws("blocked", b"a regular file");
    let nested_db = blocked.join("store.kg");
    let run = fx.run(
        &[],
        &[
            "wiki",
            "import",
            docs,
            "--db",
            nested_db.to_str().expect("db"),
            "--knowledge",
            &fx.knowledge,
        ],
    );
    assert_eq!(run.code, Some(1), "{}", run.report());
    assert!(
        run.stderr.contains("Error: cannot write the store:"),
        "{}",
        run.stderr
    );
}

#[test]
fn import_usage_errors_exit_two() {
    let fx = DocFixture::new("docimp-usage");
    fx.write("note.md", b"# Note\n\nbody\n");
    let run = fx.wiki(&[], &["wiki", "import", fx.docs.to_str().expect("docs")]);
    assert!(run.ok(), "{}", run.report());
    let cases: Vec<Vec<&str>> = vec![
        vec!["wiki", "import", "--frobnicate"],
        vec!["wiki", "import"],
        vec!["wiki", "search", "q", "--limit", "0"],
        vec!["wiki", "search", "q", "--threshold", "1.5"],
        vec!["wiki", "show"],
        vec!["wiki", "remove"],
    ];
    for args in &cases {
        let run = fx.run(&[], args);
        assert_eq!(run.code, Some(2), "{}: {}", args.join(" "), run.report());
        assert!(run.stderr.contains("error:"), "{}", run.stderr);
        assert!(run.stdout.is_empty(), "{}", run.stdout);
    }
    let run = fx.run(&[], &["wiki", "import"]);
    assert!(run.stderr.contains("Usage: cairn"), "{}", run.stderr);
    let status = fx.status();
    assert!(
        status.stdout.contains("Document pages: 1  "),
        "{}",
        status.stdout
    );
}

#[test]
fn import_skips_invalid_utf8_unsupported_types_and_textless_documents() {
    let fx = DocFixture::new("docimp-skip");
    fx.write("bad.md", &[0xFF, 0xFE, b'a', b'\n']);
    fx.write("img.png", b"\x89PNG\r\n");
    fx.copy_fixture("blank.pdf", "blank.pdf");
    fx.write("empty.md", b"\n\n   \n");
    fx.write("good.md", b"# Good\n\nbody\n");
    let run = fx.wiki(&[], &["wiki", "import", fx.docs.to_str().expect("docs")]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains("skipped  bad.md  not valid UTF-8"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("skipped  img.png  unsupported file type (.png)"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("skipped  blank.pdf  no extractable text"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("skipped  empty.md  no extractable text"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("created  good.md  page wiki/documents/good"),
        "{}",
        run.stdout
    );
    assert!(run.ok(), "{}", run.report());
}

#[test]
fn import_skips_documents_that_cannot_be_converted() {
    let fx = DocFixture::new("docimp-convert");
    fx.write("damaged.pdf", b"%PDF-1.4 garbage");
    fx.write("damaged.docx", b"not a zip at all");
    fx.write("good.md", b"# Good\n\nbody\n");
    let run = fx.wiki(&[], &["wiki", "import", fx.docs.to_str().expect("docs")]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("skipped  damaged.pdf  cannot be converted:"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("skipped  damaged.docx  cannot be converted:"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("created  good.md  page wiki/documents/good"),
        "{}",
        run.stdout
    );
}

#[test]
fn import_refuses_files_over_ten_mib_and_imports_exactly_ten() {
    let fx = DocFixture::new("docimp-10mib");
    let mib = 10 * 1024 * 1024;
    fx.write("exact.md", &vec![b'a'; mib]);
    fx.write("big.md", &vec![b'a'; mib + 1]);
    let run = fx.wiki(&[], &["wiki", "import", fx.docs.to_str().expect("docs")]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("skipped  big.md  file is larger than 10 MiB (10485761 bytes)"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("created  exact.md  page wiki/documents/exact, 2000 passage(s)"),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("not indexed"), "{}", run.stdout);
}

#[test]
fn import_skips_a_symbolic_link_and_an_unreadable_file_with_their_reasons() {
    let fx = DocFixture::new("docimp-unreadable");
    fx.write("good.md", b"# Good\n\nbody\n");
    let outside = fx.write_ws("outside.md", b"# Outside\n\nbody\n");
    let _ = &outside;
    #[cfg(unix)]
    let locked = fx.write("locked.md", b"# Locked\n\nsecret body\n");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, fx.docs.join("link.md")).expect("symlink");
        let mut perms = std::fs::metadata(&locked).expect("meta").permissions();
        use std::os::unix::fs::PermissionsExt;
        perms.set_mode(0o000);
        std::fs::set_permissions(&locked, perms).expect("chmod");
    }
    let run = fx.wiki(&[], &["wiki", "import", fx.docs.to_str().expect("docs")]);
    assert!(run.ok(), "{}", run.report());
    #[cfg(unix)]
    {
        assert!(
            run.stdout
                .contains("skipped  link.md  symbolic link (not followed)"),
            "{}",
            run.stdout
        );
        if std::fs::read(&locked).is_err() {
            assert!(
                run.stdout.contains("skipped  locked.md  cannot be read:"),
                "{}",
                run.stdout
            );
        }
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&locked).expect("meta").permissions();
        perms.set_mode(0o644);
        std::fs::set_permissions(&locked, perms).expect("restore");
    }
    assert!(
        run.stdout
            .contains("created  good.md  page wiki/documents/good"),
        "{}",
        run.stdout
    );
}

#[test]
fn import_refuses_a_word_document_past_the_decompression_bound() {
    let fx = DocFixture::new("docimp-bomb");
    fx.copy_fixture("bomb.docx", "bomb.docx");
    fx.write("good.md", b"# Good\n\nbody\n");
    let run = fx.wiki(&[], &["wiki", "import", fx.docs.to_str().expect("docs")]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains(
            "skipped  bomb.docx  cannot be converted: word/document.xml exceeds decompressed size limit"
        ),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("created  good.md  page wiki/documents/good"),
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
}

#[test]
fn import_follows_no_link_loop_and_writes_only_inside_the_bundle() {
    let fx = DocFixture::new("docimp-loop");
    fx.write("a.md", b"# A\n\nbody a\n");
    fx.write("!!!/inner.md", b"# Inner\n\ninner body\n");
    fx.write(",,,.md", b"# Bang\n\nbang body\n");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&fx.docs, fx.docs.join("loop")).expect("symlink loop");
    let mut before = std::collections::BTreeMap::<String, u64>::new();
    collect_sizes(&fx.docs, &fx.docs, &mut before);
    let run = fx.wiki(&[], &["wiki", "import", fx.docs.to_str().expect("docs")]);
    assert!(run.ok(), "{}", run.report());
    #[cfg(unix)]
    assert!(
        run.stdout
            .contains("skipped  loop  symbolic link (not followed)"),
        "{}",
        run.stdout
    );
    let mut after = std::collections::BTreeMap::<String, u64>::new();
    collect_sizes(&fx.docs, &fx.docs, &mut after);
    assert_eq!(before, after, "the source tree must be untouched");
    let bundle = fx.knowledge_path().join("wiki").join("documents");
    let mut pages = 0;
    for md in markdown_under(&fx.knowledge_path()) {
        // log.md at the bundle root is bookkeeping, not a page.
        if Path::new(&md).parent().expect("parent") == fx.knowledge_path() {
            continue;
        }
        assert!(
            Path::new(&md).starts_with(&bundle),
            "page outside the bundle: {md}"
        );
        pages += 1;
    }
    assert_eq!(pages, 3, "every page lies inside wiki/documents");
    let status = fx.status();
    assert!(
        status.stdout.contains("Document pages: 3  "),
        "{}",
        status.stdout
    );
}

fn collect_sizes(
    root: &std::path::Path,
    base: &std::path::Path,
    out: &mut std::collections::BTreeMap<String, u64>,
) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_sizes(&path, base, out);
        } else if let Ok(meta) = std::fs::metadata(&path) {
            let rel = path
                .strip_prefix(base)
                .expect("under base")
                .to_string_lossy()
                .into_owned();
            out.insert(rel, meta.len());
        }
    }
}

fn markdown_under(root: &std::path::Path) -> Vec<String> {
    let mut out = Vec::new();
    collect_markdown(root, &mut out);
    out
}

fn collect_markdown(root: &std::path::Path, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_markdown(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "md") {
            out.push(path.to_string_lossy().into_owned());
        }
    }
}

#[test]
fn import_completes_with_an_unreachable_embedding_server() {
    let fx = DocFixture::new("docimp-dead");
    fx.write("n1.md", b"# N1\n\none a\n\n## S\none b\n");
    fx.write("n2.md", b"# N2\n\ntwo a\n");
    let env = no_backend_env();
    let run = fx.wiki(&env, &["wiki", "import", fx.docs.to_str().expect("docs")]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("created  n1.md  page wiki/documents/n1, 2 passage(s), 0 embedded"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains(
            "Embedded 0 passage(s); 3 awaiting embedding -- run `cairn wiki import PATH` again once an embedding backend is available."
        ),
        "{}",
        run.stdout
    );
}

#[test]
fn import_honours_the_store_and_bundle_overrides() {
    let fx = DocFixture::new("docimp-overrides");
    fx.write("note.md", b"# Override\n\noverride body\n");
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["wiki", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        fx.knowledge_path().join("wiki/documents/note.md").exists(),
        "the page must live in the named bundle"
    );
    let run = fx.wiki(&[], &["wiki", "search", "override"]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains("page: wiki/documents/note"),
        "{}",
        run.stdout
    );
    let run = fx.wiki(&[], &["wiki", "show", "wiki/documents/note"]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.starts_with("Override\nSource: "),
        "{}",
        run.stdout
    );
    let mut stray = Vec::new();
    stray_homes(&fx.home, &mut stray);
    assert!(
        stray.is_empty(),
        "the workspace's own store and bundle were created: {stray:?}"
    );
    let run = fx.wiki(&[], &["wiki", "remove", "wiki/documents/note"]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("Removed document page 'wiki/documents/note' and its 1 passage(s)."),
        "{}",
        run.stdout
    );
}

/// Any `.kg` store or `.knowledge` bundle created anywhere under `home`.
fn stray_homes(home: &Path, found: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(home) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = path.file_name().and_then(|name| name.to_str());
        if matches!(name, Some(".kg") | Some(".knowledge")) {
            found.push(path);
        } else if path.is_dir() {
            stray_homes(&path, found);
        }
    }
}

#[test]
fn import_suffixes_empty_and_reserved_id_segments_so_every_page_is_listed() {
    let fx = DocFixture::new("docimp-suffix");
    fx.write("index.md", b"# Index Doc\n\nindexbody text\n");
    fx.write("log.md", b"# Log Doc\n\nlogbody text\n");
    fx.write("??/note.md", b"# Odd Folder\n\noddbody text\n");
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["wiki", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    let page_of = |report: &str, file: &str| -> String {
        report
            .lines()
            .find(|line| line.contains(&format!("{file}  page wiki/documents/")))
            .and_then(|line| line.split("  page ").nth(1))
            .and_then(|rest| rest.split(", ").next())
            .expect("page id")
            .to_string()
    };
    let created: Vec<String> = ["index.md", "log.md", "??/note.md"]
        .iter()
        .map(|file| page_of(&run.stdout, file))
        .collect();
    for id in &created {
        let run = fx.wiki(&[], &["wiki", "show", id]);
        assert!(run.ok(), "{id}: {}", run.report());
    }
    assert_eq!(
        created
            .iter()
            .filter(|id| id.starts_with("wiki/documents/index-"))
            .count(),
        1,
        "{}",
        run.stdout
    );
    assert_eq!(
        created
            .iter()
            .filter(|id| id.starts_with("wiki/documents/log-"))
            .count(),
        1,
        "{}",
        run.stdout
    );
    assert_eq!(
        created
            .iter()
            .filter(|id| id.starts_with("wiki/documents/doc-"))
            .count(),
        1,
        "{}",
        run.stdout
    );
    let run = fx.wiki(&[], &["wiki", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    let again: Vec<String> = ["index.md", "log.md", "??/note.md"]
        .iter()
        .map(|file| page_of(&run.stdout, file))
        .collect();
    assert_eq!(created, again, "{}", run.stdout);
    let status = fx.status();
    assert!(
        status
            .stdout
            .contains("Document pages: 3  passages=3  awaiting-embedding=0"),
        "{}",
        status.stdout
    );
    for (id, word) in created.iter().zip(["indexbody", "logbody", "oddbody"]) {
        let run = fx.wiki(&[], &["wiki", "search", word]);
        assert!(run.ok(), "{}", run.report());
        assert!(
            run.stdout.contains(&format!("page: {id}")),
            "{}",
            run.stdout
        );
    }
}

#[test]
fn import_splits_passages_at_headings_only() {
    let fx = DocFixture::new("docsplit-headings");
    fx.write(
        "split.md",
        b"opening marker line\n# Marker Title\nunder title marker\n## Alpha\nalpha marker text\n## Empty\n## Beta\nbeta marker text\n```rust\n# not a heading marker\n```\n### Gamma\ngamma marker text\n",
    );
    let docs = fx.docs.to_str().expect("docs");
    let no_backend = no_backend_env();
    let run = fx.wiki(&no_backend, &["wiki", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("created  split.md  page wiki/documents/split, 5 passage(s), 0 embedded"),
        "{}",
        run.stdout
    );
    let run = fx.wiki(&[], &["wiki", "search", "marker"]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains("5 document passage(s) for 'marker':"),
        "{}",
        run.stdout
    );
    let hits = hit_lines(&run.stdout);
    assert_eq!(hits.len(), 5, "{}", run.stdout);
    assert!(
        hits.iter()
            .filter(|line| line.contains("Marker Title > (start of document)"))
            .count()
            == 2,
        "{}",
        run.stdout
    );
    assert!(
        hits.iter()
            .any(|line| line.contains("Marker Title > Alpha")),
        "{}",
        run.stdout
    );
    assert!(
        hits.iter().any(|line| line.contains("Marker Title > Beta")),
        "{}",
        run.stdout
    );
    assert!(
        hits.iter()
            .any(|line| line.contains("Marker Title > Beta > Gamma")),
        "{}",
        run.stdout
    );
}

#[test]
fn import_cuts_a_long_passage_into_consecutive_passages() {
    let fx = DocFixture::new("docsplit-cut");
    let mut wide = String::from("startmark ");
    wide.push_str(&"x".repeat(2068));
    wide.push_str(" midmark ");
    wide.push_str(&"x".repeat(2405));
    wide.push_str(" endmark");
    let exact = format!("exact2048 {}", "x".repeat(2038));
    let over_line_one = format!("over2049 {}", "x".repeat(1000));
    let over_line_two = format!("{} tailmark", "x".repeat(1030));
    assert_eq!(wide.chars().count(), 4500);
    assert_eq!(exact.chars().count(), 2048);
    assert_eq!(
        over_line_one.chars().count() + over_line_two.chars().count() + 1,
        2049
    );
    let note = format!(
        "# Note\n\n## Wide\n\n{wide}\n\n## Exact\n\n{exact}\n\n## Over\n\n{over_line_one}\n{over_line_two}\n"
    );
    fx.write("long.md", note.as_bytes());
    let docs = fx.docs.to_str().expect("docs");
    let no_backend = no_backend_env();
    let run = fx.wiki(&no_backend, &["wiki", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("created  long.md  page wiki/documents/long, 6 passage(s), 0 embedded"),
        "{}",
        run.stdout
    );
    for (marker, place) in [
        ("startmark", "Note > Wide"),
        ("midmark", "Note > Wide"),
        ("endmark", "Note > Wide"),
        ("exact2048", "Note > Exact"),
        ("over2049", "Note > Over"),
        ("tailmark", "Note > Over"),
    ] {
        let run = fx.wiki(&[], &["wiki", "search", marker]);
        assert!(run.ok(), "{}", run.report());
        assert!(
            run.stdout
                .contains(&format!("1 document passage(s) for '{marker}':")),
            "{}",
            run.stdout
        );
        let hits = hit_lines(&run.stdout);
        assert_eq!(hits.len(), 1, "{marker}: {}", run.stdout);
        assert!(hits[0].contains(place), "{marker}: {}", hits[0]);
    }
}

#[test]
fn import_keeps_the_first_two_thousand_passages_and_reports_the_rest() {
    let fx = DocFixture::new("docsplit-cap");
    let sections = |count: usize| -> String {
        let mut note = String::from("# Cap note\n");
        for section in 1..=count {
            note.push_str(&format!("\n## Section {section}\n\nkeep{section} here\n"));
        }
        note
    };
    fx.write("cap.md", sections(2050).as_bytes());
    fx.write("full.md", sections(2000).as_bytes());
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["wiki", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains(
            "created  cap.md  page wiki/documents/cap, 2000 passage(s), 50 not indexed, 2000 embedded",
        ),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("created  full.md  page wiki/documents/full, 2000 passage(s), 2000 embedded"),
        "{}",
        run.stdout
    );
    let run = fx.wiki(&[], &["wiki", "search", "keep1500"]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains("page: wiki/documents/cap"),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("Section 1500"), "{}", run.stdout);
    let run = fx.wiki(&[], &["wiki", "search", "keep2000"]);
    assert!(run.ok(), "{}", run.report());
    assert!(run.stdout.contains("Section 2000"), "{}", run.stdout);
    for dropped in ["keep2040", "keep2050"] {
        let run = fx.wiki(&[], &["wiki", "search", dropped]);
        assert!(run.ok(), "{}", run.report());
        assert!(!run.stdout.contains("Section 2040"), "{}", run.stdout);
        assert!(!run.stdout.contains("Section 2050"), "{}", run.stdout);
    }
}

#[test]
fn import_embeds_every_passage_with_its_vector() {
    let fx = DocFixture::new("docimp-embed-all");
    fx.write(
        "words.md",
        b"# Words\n\n## One\n\nalphaword\n\n## Two\n\nbetaword\n\n## Three\n\ngammaword\n\n## Four\n\ndeltaword\n",
    );
    let server = FakeServer::with_responder(|text| {
        if text.contains("alphaword") {
            unit(&[1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0])
        } else if text.contains("betaword") {
            unit(&[0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0])
        } else if text.contains("gammaword") {
            unit(&[0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0])
        } else {
            unit(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0])
        }
    });
    let note = fx.docs.join("words.md").to_str().expect("note").to_string();
    let mut env = server.env();
    env.extend([
        ("CAIRN_DB", fx.db.clone()),
        ("CAIRN_KNOWLEDGE", fx.knowledge.clone()),
    ]);
    let import_args = ["wiki", "import", &note];
    let run = run_cairn(&fx.home, Some(&fx.ws), &env, &import_args, None);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("created  words.md  page wiki/documents/words, 4 passage(s), 4 embedded"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains("Embedded 4 passage(s)."),
        "{}",
        run.stdout
    );
    let status_args = ["wiki", "status", "--knowledge", &fx.knowledge];
    let run = run_cairn(&fx.home, Some(&fx.ws), &env, &status_args, None);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("Document pages: 1  passages=4  awaiting-embedding=0"),
        "{}",
        run.stdout
    );
    for (word, place) in [
        ("alphaword", "Words > One"),
        ("betaword", "Words > Two"),
        ("gammaword", "Words > Three"),
        ("deltaword", "Words > Four"),
    ] {
        let args = ["wiki", "search", word];
        let run = run_cairn(&fx.home, Some(&fx.ws), &env, &args, None);
        assert!(run.ok(), "{}", run.report());
        assert_eq!(
            hit_lines(&run.stdout),
            vec![&format!("  [semantic] {place}")][..],
            "{}",
            run.stdout
        );
    }
}

#[test]
fn import_without_a_backend_stores_passages_unembedded_and_says_so() {
    let fx = DocFixture::new("docimp-no-backend");
    fx.write(
        "a.md",
        b"# A\n\n## One\n\nbackfillword one\n\n## Two\n\nbackfillword two\n\n## Three\n\nbackfillword three\n",
    );
    fx.write(
        "b.md",
        b"# B\n\n## Four\n\nbackfillword four\n\n## Five\n\nbackfillword five\n",
    );
    let docs = fx.docs.to_str().expect("docs");
    let no_backend = no_backend_env();
    let run = fx.wiki(&no_backend, &["wiki", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("created  a.md  page wiki/documents/a, 3 passage(s), 0 embedded"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("created  b.md  page wiki/documents/b, 2 passage(s), 0 embedded"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains(
            "Embedded 0 passage(s); 5 awaiting embedding -- run `cairn wiki import PATH` \
             again once an embedding backend is available.",
        ),
        "{}",
        run.stdout
    );
    assert_eq!(
        run.stderr.trim(),
        "Warning: no embedding backend is available; passages are stored without embeddings."
    );
    for id in ["wiki/documents/a", "wiki/documents/b"] {
        let run = fx.wiki(&[], &["wiki", "show", id]);
        assert!(run.ok(), "{}", run.report());
    }
    let run = fx.wiki(&no_backend, &["wiki", "search", "backfillword"]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("5 document passage(s) for 'backfillword':"),
        "{}",
        run.stdout
    );
}

#[test]
fn import_and_search_continue_past_unreadable_and_unconvertable_files() {
    let fx = DocFixture::new("docimp-continue");
    fx.write("good.md", b"# Good\n\nresilient body\n");
    fx.write("broken.docx", b"definitely not a real docx container");
    fx.write("badutf8.md", &[0xFF, 0xFE, b'a']);
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["wiki", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("skipped  broken.docx  cannot be converted:"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains("skipped  badutf8.md  not valid UTF-8"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("created  good.md  page wiki/documents/good, 1 passage(s), 1 embedded"),
        "{}",
        run.stdout
    );
    fx.write("pair/a.md", b"# A\n\ndamaged word\n");
    fx.write("pair/b.md", b"# B\n\nsurviving word\n");
    let pair = fx.docs.join("pair").to_str().expect("pair").to_string();
    let run = fx.wiki(&[], &["wiki", "import", &pair]);
    assert!(run.ok(), "{}", run.report());
    let page = fx.knowledge_path().join("wiki/documents/a.md");
    std::fs::remove_file(&page).expect("remove page");
    std::fs::create_dir(&page).expect("damage page");
    let no_backend = no_backend_env();
    let run = fx.wiki(&no_backend, &["wiki", "search", "surviving"]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains("page: wiki/documents/b"),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("wiki/documents/a"), "{}", run.stdout);
}
