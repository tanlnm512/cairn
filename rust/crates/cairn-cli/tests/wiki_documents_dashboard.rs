// F4
//! Dashboard proofs for the imported-document surfaces (FR-015, FR-017 to
//! FR-019, NFR-003, NFR-009, NFR-010); documents are seeded through the T002
//! import library. TC-103 (focus ring, order, reflow) stays MANUAL, untested.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::thread::ThreadId;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;

use cairn_cli::dashboard::{AppState, router};
use cairn_query::tools_documents::import::{ImportRequest, import_documents};
use cairn_store::schema;

/// Holder of the shared env vars: the owning thread and its nesting depth.
static ENV_STATE: OnceLock<Mutex<(Option<ThreadId>, u32)>> = OnceLock::new();

/// Reentrant exclusion for the env vars: one test may serve two fixtures in
/// turn on its own thread while the other test threads stay out.
struct EnvGuard;

impl Drop for EnvGuard {
    fn drop(&mut self) {
        let state = ENV_STATE.get_or_init(|| Mutex::new((None, 0)));
        let mut held = state.lock().unwrap_or_else(|p| p.into_inner());
        held.1 = held.1.saturating_sub(1);
        if held.1 == 0 {
            held.0 = None;
        }
    }
}

fn env_lock() -> EnvGuard {
    let state = ENV_STATE.get_or_init(|| Mutex::new((None, 0)));
    let me = std::thread::current().id();
    let mut held: MutexGuard<'_, (Option<ThreadId>, u32)> =
        state.lock().unwrap_or_else(|p| p.into_inner());
    loop {
        match held.0 {
            Some(id) if id == me => break,
            Some(_) => {
                drop(held);
                std::thread::yield_now();
                held = state.lock().unwrap_or_else(|p| p.into_inner());
            }
            None => {
                held.0 = Some(me);
                held.1 = 1;
                return EnvGuard;
            }
        }
    }
    held.1 += 1;
    EnvGuard
}

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scratch(tag: &str) -> TempDir {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "cairn-wikidash-{tag}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    TempDir(dir)
}

fn import_from(path: &Path, db: &Path, knowledge: &Path, redact: bool) {
    let request = ImportRequest {
        path: path.to_path_buf(),
        db: db.to_path_buf(),
        knowledge: knowledge.to_path_buf(),
        redact,
        dry_run: false,
    };
    let report = import_documents(&request, &mut |_| {}).expect("import succeeds");
    assert!(
        report.created > 0,
        "documents imported: created {} skipped {}",
        report.created,
        report.skipped
    );
}

/// Write the named markdown files into `docs` and import the folder in one
/// run; no import runs when no files are named.
fn import_texts(docs: &Path, db: &Path, knowledge: &Path, files: &[(&str, &str)], redact: bool) {
    if files.is_empty() {
        return;
    }
    for (name, body) in files {
        std::fs::write(docs.join(name), body).expect("write source document");
    }
    import_from(docs, db, knowledge, redact);
}

fn write_wiki_page(knowledge: &Path) {
    let path = knowledge.join("wiki/pages/yarl/overview.md");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        "---\ntype: Wiki-Article\ntitle: Overview\ngenerated:\n  at: 2026-10-05T00:00:00Z\ncommit_sha: headsha\n---\n# Overview\n\nWiki prose about permeate too.\n",
    )
    .unwrap();
    std::fs::create_dir_all(knowledge.join("_wiki")).unwrap();
    std::fs::write(
        knowledge.join("_wiki/manifest.json"),
        r#"{"schema": "cairn-wiki-manifest-3", "pages": {"yarl/overview": {"title": "Overview", "description": "d", "input_hash": "h", "seeds": {"symbols": ["run_app"]}}}}"#,
    )
    .unwrap();
}

/// A minimal single-page PDF with an Info title, in the shape the converter's
/// own fixture tests parse.
fn pdf_with_title(title: &str, text: &str) -> Vec<u8> {
    let content = format!("BT /F1 12 Tf 72 720 Td ({text}) Tj ET");
    let objects = [
        "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_string(),
        "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_string(),
        "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>\nendobj\n".to_string(),
        format!(
            "4 0 obj\n<< /Length {} >>\nstream\n{content}\nendstream\nendobj\n",
            content.len()
        ),
        "5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_string(),
        format!("6 0 obj\n<< /Title ({title}) >>\nendobj\n"),
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for object in &objects {
        offsets.push(out.len() as u32);
        out.extend_from_slice(object.as_bytes());
    }
    let xref_at = out.len();
    out.extend_from_slice(b"xref\n0 7\n0000000000 65535 f \n");
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size 7 /Root 1 0 R /Info 6 0 R >>\nstartxref\n{xref_at}\n%%EOF\n")
            .as_bytes(),
    );
    out
}

/// One served dashboard over a scratch store, seeded by the closure which
/// receives the created docs folder, the db path and the knowledge path.
struct Serving {
    app: axum::Router,
    #[allow(dead_code)]
    env: EnvGuard,
    #[allow(dead_code)]
    dir: TempDir,
    db: PathBuf,
    knowledge: PathBuf,
}

impl Serving {
    fn new(tag: &str, wiki_page: bool, seed: impl FnOnce(&Path, &Path, &Path)) -> Serving {
        let env = env_lock();
        // SAFETY: single-threaded test process section under env_lock.
        unsafe { std::env::set_var("CAIRN_EMBED_BACKEND", "hash") };
        let dir = scratch(tag);
        let db = dir.0.join("store.kg");
        let knowledge = dir.0.join("knowledge");
        std::fs::create_dir_all(&knowledge).unwrap();
        let conn = schema::open_initialized(&db).expect("open initialized store");
        drop(conn);
        if wiki_page {
            write_wiki_page(&knowledge);
        }
        let docs = dir.0.join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        seed(&docs, &db, &knowledge);
        let app = router(AppState::new(
            Some(db.to_string_lossy().into_owned()),
            Some(knowledge.to_string_lossy().into_owned()),
        ));
        Serving {
            app,
            env,
            dir,
            db,
            knowledge,
        }
    }

    fn with_texts(tag: &str, files: &[(&str, &str)], wiki_page: bool) -> Serving {
        Serving::new(tag, wiki_page, |docs, db, knowledge| {
            import_texts(docs, db, knowledge, files, true);
        })
    }

    async fn get(&self, uri: &str) -> (StatusCode, String) {
        self.send(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
    }

    async fn get_hx(&self, uri: &str) -> (StatusCode, String) {
        self.send(
            Request::builder()
                .uri(uri)
                .header("HX-Request", "true")
                .body(Body::empty())
                .unwrap(),
        )
        .await
    }

    async fn post(&self, uri: &str) -> (StatusCode, String) {
        self.send(
            Request::builder()
                .method("POST")
                .uri(uri)
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::empty())
                .unwrap(),
        )
        .await
    }

    async fn send(&self, request: Request<Body>) -> (StatusCode, String) {
        let response = self.app.clone().oneshot(request).await.expect("response");
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), 1 << 22)
            .await
            .map(|bytes| unescape(&String::from_utf8_lossy(&bytes)))
            .unwrap_or_default();
        (status, body)
    }
}

/// minijinja escapes `/` in attributes; reverse that one so hrefs read plain.
fn unescape(body: &str) -> String {
    body.replace("&#x2f;", "/")
}

fn hrefs(body: &str, prefix: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(at) = rest.find("href=\"") {
        rest = &rest[at + 6..];
        if let Some(end) = rest.find('"') {
            let href = &rest[..end];
            if href.starts_with(prefix) {
                out.push(href.to_string());
            }
            rest = &rest[end..];
        } else {
            break;
        }
    }
    out
}

/// True when every `<a ` opens a real link with a destination.
fn every_anchor_has_href(body: &str) -> bool {
    let mut rest = body;
    while let Some(at) = rest.find("<a ") {
        let tail = &rest[at..].chars().take(160).collect::<String>();
        if !tail.contains("href=") {
            return false;
        }
        rest = &rest[at + 3..];
    }
    true
}

fn count(body: &str, needle: &str) -> usize {
    body.matches(needle).count()
}

fn twelve_passage_doc() -> String {
    let mut text = String::from("# Twelve\npermeate intro before any heading\n");
    for section in 1..=12 {
        text.push_str(&format!("## Section {section}\npermeate note {section}\n"));
    }
    text
}

#[tokio::test]
async fn catalog_lists_documents_beside_the_generated_pages() {
    let serving = Serving::new("tc064", true, |docs, db, knowledge| {
        std::fs::write(
            docs.join("zebra.pdf"),
            pdf_with_title("Zebra", "Zebra stripes guide"),
        )
        .unwrap();
        import_texts(
            docs,
            db,
            knowledge,
            &[
                ("alpha.md", "# Apple\nalpha fruit notes\n"),
                ("beta.md", "# Apple\nbeta fruit notes\n"),
                ("mango.md", "# Mango\nmango fruit notes\n"),
            ],
            true,
        );
    });
    let (status, body) = serving.get("/wiki").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body.contains(">Overview</a>"),
        "generated pages still listed: {body}"
    );
    assert!(
        body.contains("Documents <span class=\"muted\">(4)</span>"),
        "{body}"
    );
    assert!(
        body.contains("Document</th>") && body.contains("Source</th>"),
        "{body}"
    );
    let mut last = 0;
    for tail in ["alpha", "beta", "mango", "zebra"] {
        let at = body
            .find(&format!("/documents/{tail}\""))
            .unwrap_or_else(|| panic!("/documents/{tail} missing: {body}"));
        assert!(
            at > last,
            "documents ordered by title then id around {tail}"
        );
        last = at;
    }
    assert!(
        body.contains("zebra.pdf</code>") && body.contains(">PDF</span>"),
        "the pdf names its file and format label: {body}"
    );
    assert!(
        body.contains("alpha fruit notes"),
        "excerpt after the title: {body}"
    );

    let bare = Serving::with_texts("tc064bare", &[], true);
    let (status, body) = bare.get("/wiki").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains(">Overview</a>"), "{body}");
    assert!(
        body.contains(
            "No documents imported yet — import some with <code>cairn wiki import PATH</code>."
        ),
        "{body}"
    );
}

#[tokio::test]
async fn catalog_search_lists_up_to_ten_passages_linked_at_their_passage() {
    let serving = Serving::with_texts("tc065", &[("twelve.md", &twelve_passage_doc())], true);
    let (status, body) = serving.get_hx("/wiki?q=permeate").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(count(&body, "doc-passage-hit"), 10, "at most ten: {body}");
    let links = hrefs(&body, "/documents/");
    assert_eq!(links.len(), 10, "{body}");
    for link in &links {
        assert!(
            link.contains("?passage=") && link.contains("#passage-"),
            "{link}"
        );
    }
    assert!(
        body.contains("Twelve &gt; (start of document)"),
        "the pre-heading passage names its position: {body}"
    );
    assert!(body.contains("Twelve &gt; Section 3</a>"), "{body}");
    assert!(
        body.contains("<code>wiki/documents/twelve</code> · "),
        "{body}"
    );

    let (status, body) = serving.get_hx("/wiki?q=p").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        count(&body, "doc-passage-hit"),
        0,
        "one character searches no passage: {body}"
    );
    assert!(
        body.contains("/documents/twelve"),
        "the documents still list: {body}"
    );

    let (status, body) = serving.get_hx("/wiki?q=zzzznomatch").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains(
            "No document passages match — try other words, or an exact term such as a name or code."
        ),
        "{body}"
    );
}

#[tokio::test]
async fn catalog_search_works_as_a_form_submit_and_as_an_in_place_refresh() {
    let serving = Serving::with_texts("tc066", &[("twelve.md", &twelve_passage_doc())], true);
    let (status, page) = serving.get("/wiki?q=permeate").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert!(
        page.contains("<h1>Wiki</h1>"),
        "a submit returns the whole page: {page}"
    );
    assert!(page.contains("doc-passage-hit"), "{page}");

    let (status, fragment) = serving.get_hx("/wiki?q=permeate").await;
    assert_eq!(status, StatusCode::OK);
    assert!(fragment.contains("doc-passage-hit"), "{fragment}");
    assert!(
        !fragment.contains("<h1>Wiki</h1>"),
        "the refresh returns the region alone: {fragment}"
    );
    assert!(fragment.contains("id=\"wiki-results\""), "{fragment}");

    let (_, wired) = serving.get("/wiki").await;
    assert!(wired.contains("hx-get=\"/wiki\""), "{wired}");
    assert!(wired.contains("hx-target=\"#wiki-results\""), "{wired}");
    assert!(
        wired.contains("hx-trigger=\"input changed delay:300ms\""),
        "{wired}"
    );
    assert!(wired.contains("hx-indicator=\"#wiki-results\""), "{wired}");
}

#[tokio::test]
async fn catalog_follows_each_typed_query_and_a_submit_gives_the_same_results() {
    let serving = Serving::with_texts(
        "tc067",
        &[
            ("twelve.md", &twelve_passage_doc()),
            (
                "other.md",
                "# Other\nwander note one\n## Deep\nwander note two\n",
            ),
        ],
        true,
    );
    for query in ["permeate", "wander"] {
        let (_, fragment) = serving.get_hx(&format!("/wiki?q={query}")).await;
        assert!(!fragment.contains("<h1>Wiki</h1>"), "{fragment}");
        let fragment_links = hrefs(&fragment, "/documents/");
        assert!(!fragment_links.is_empty(), "{fragment}");

        let (_, page) = serving.get(&format!("/wiki?q={query}")).await;
        assert!(page.contains("<h1>Wiki</h1>"), "{page}");
        let page_links = hrefs(&page, "/documents/");
        assert_eq!(
            fragment_links, page_links,
            "a submit of '{query}' gives the same passages in the same order"
        );
    }
    let (_, fragment) = serving.get_hx("/wiki").await;
    assert!(!fragment.contains("<h1>Wiki</h1>"), "{fragment}");
    assert!(
        fragment.contains("/documents/twelve"),
        "documents list with the field emptied: {fragment}"
    );
    assert!(
        fragment.contains(">Overview</a>"),
        "generated pages with the field emptied: {fragment}"
    );
}

#[tokio::test]
async fn catalog_search_says_why_matches_are_keyword_only_or_the_store_is_unavailable() {
    let serving = Serving::with_texts(
        "tc049",
        &[(
            "notes.md",
            "# Notes\nover word one\n## Deep\nover word two\n",
        )],
        true,
    );
    let (_, page) = serving.get_hx("/wiki?q=over").await;
    assert!(
        page.contains(">Overview</a>"),
        "generated pages still show: {page}"
    );

    {
        let conn = rusqlite::Connection::open(&serving.db).unwrap();
        conn.execute(
            "DELETE FROM document_embeddings WHERE passage_index = 0",
            [],
        )
        .unwrap();
    }
    let (_, body) = serving.get_hx("/wiki?q=over").await;
    assert!(body.contains("doc-passage-hit"), "{body}");
    assert!(
        body.contains("Keyword matches only — 1 of 2 passages are not embedded."),
        "{body}"
    );
    assert!(body.contains("cairn wiki import PATH"), "{body}");

    unsafe {
        std::env::set_var("CAIRN_EMBED_BACKEND", "server");
        std::env::set_var("CAIRN_EMBED_BASE_URL", "http://127.0.0.1:1/v1");
    }
    let (_, body) = serving.get_hx("/wiki?q=over").await;
    unsafe {
        std::env::set_var("CAIRN_EMBED_BACKEND", "hash");
        std::env::remove_var("CAIRN_EMBED_BASE_URL");
    }
    assert!(
        body.contains("Keyword matches only — the embedding backend is unavailable."),
        "{body}"
    );
    assert!(body.contains("doc-passage-hit"), "{body}");

    std::fs::write(&serving.db, b"not a database at all").unwrap();
    let (_, body) = serving.get_hx("/wiki?q=over").await;
    assert!(
        body.contains("Document search is unavailable: the store database could not be read"),
        "{body}"
    );
    assert!(body.contains(">Overview</a>"), "{body}");

    std::fs::remove_file(&serving.db).unwrap();
    let (_, body) = serving.get_hx("/wiki?q=over").await;
    assert!(
        body.contains("Document search is unavailable: this workspace has no store database yet."),
        "{body}"
    );
}

#[tokio::test]
async fn reading_view_shows_title_source_contents_and_the_whole_document() {
    let guide = "# Garden Guide\nintro line\n## Planting\n### Seeds\nseed text\n- list one\n- list two\n\n| A | B |\n| --- | --- |\n| 1 | 2 |\n\n```rust\nlet x = 1;\n```\n## Watering\nwater text\n";
    let serving = Serving::with_texts(
        "tc068",
        &[
            ("guide.md", guide),
            ("checklists.md", "checklist line one\nchecklist line two\n"),
        ],
        false,
    );
    let (status, body) = serving.get("/documents/guide").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body.contains("aria-label=\"Breadcrumb\"") && body.contains("<span>Garden Guide</span>"),
        "breadcrumb names the title: {body}"
    );
    assert_eq!(
        count(&body, "<h1"),
        1,
        "exactly one level-1 heading: {body}"
    );
    assert!(body.contains("<h1>Garden Guide</h1>"), "{body}");
    assert!(
        !body.contains("id=\"garden-guide\""),
        "the title heading shows once: {body}"
    );
    assert!(
        body.contains("<h3 id=\"planting\">Planting</h3>"),
        "headings shift one level beneath the title: {body}"
    );
    assert!(body.contains("<h4 id=\"seeds\">Seeds</h4>"), "{body}");
    assert!(
        body.contains("<li>list one</li>") && body.contains("<table>"),
        "{body}"
    );
    assert!(
        body.contains("<pre><code>let x = 1;</code></pre>"),
        "{body}"
    );
    assert!(
        body.contains("Imported from <code>") && body.contains(" · Markdown ·"),
        "{body}"
    );
    assert!(body.contains(" passages"), "{body}");
    let toc_at = body
        .find("aria-label=\"On this page\"")
        .expect("contents landmark");
    let article_at = body.find("doc-article").expect("article");
    assert!(
        toc_at < article_at,
        "the contents comes before the document: {body}"
    );
    assert!(body.contains("<summary>Contents</summary>"), "{body}");
    assert!(
        body.contains("href=\"#planting\"") && body.contains(">Planting</a>"),
        "{body}"
    );
    assert!(
        !body.contains("badge-fresh") && !body.contains("wiki-pager"),
        "no state badge or pager: {body}"
    );

    let (status, body) = serving.get("/documents/checklists").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(count(&body, "<h1"), 1, "{body}");
    assert!(
        body.contains("<h1>checklists</h1>"),
        "the title comes from the file name: {body}"
    );
}

#[tokio::test]
async fn reading_view_shows_not_found_and_unreadable_pages() {
    let serving = Serving::with_texts(
        "tc069",
        &[("present.md", "# Present\npresent body\n")],
        false,
    );
    let (status, body) = serving.get("/documents/missing").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(body.contains("<h1>Document not found</h1>"), "{body}");
    assert!(
        body.contains(
            "No imported document exists at this id. Import the file again with \
             <code>cairn wiki import PATH</code>."
        ),
        "{body}"
    );
    assert!(body.contains("href=\"/wiki\""), "{body}");

    let page = serving.knowledge.join("wiki/documents/present.md");
    std::fs::write(&page, b"\xff\xfe not utf-8 at all").unwrap();
    let (status, body) = serving.get("/documents/present").await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert!(
        body.contains("<h1>This document page cannot be read</h1>"),
        "{body}"
    );
    assert!(body.contains("The page file could not be read ("), "{body}");
    assert!(
        body.contains("). Import its source file again with <code>cairn wiki import PATH</code>."),
        "{body}"
    );
}

#[tokio::test]
async fn reading_view_opens_at_the_passage_a_result_links_to() {
    let doc = "# Sections\nintro\n## One\none body alpha\n## Two\ntwo body alpha\n## Three\nthree body alpha\n";
    let serving = Serving::with_texts("tc070", &[("sections.md", doc)], false);
    let (_, results) = serving.get_hx("/wiki?q=alpha").await;
    let link = hrefs(&results, "/documents/")
        .first()
        .expect("a passage result exists")
        .clone();
    let (status, body) = serving.get(&link).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let at = link.find("#passage-").expect("fragment names the passage");
    let index = &link[at + "#passage-".len()..];
    assert!(
        body.contains(&format!(
            "<div class=\"doc-passage is-matched\" id=\"passage-{index}\" tabindex=\"-1\"><p class=\"doc-passage-label\">Matched passage</p>"
        )),
        "{body}"
    );
    assert_eq!(
        count(&body, "doc-passage is-matched"),
        1,
        "that passage alone is marked: {body}"
    );
}

#[tokio::test]
async fn reading_view_links_imported_documents_to_each_other() {
    let serving = Serving::with_texts(
        "tc071",
        &[
            (
                "main.md",
                "# Main\nsee [target](target.md) and [headed](target.md#target-sub) and [plain](other.txt) and [absent](missing.md) and [amp](Q&A.md)\n",
            ),
            ("target.md", "# Target\nintro\n## Target Sub\nsub text\n"),
            ("other.txt", "not an imported document\n"),
            ("Q&A.md", "# Ampersand\namp body\n"),
        ],
        false,
    );
    let (status, body) = serving.get("/documents/main").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body.contains("<a href=\"/documents/target\">target</a>"),
        "{body}"
    );
    assert!(
        body.contains("<a href=\"/documents/target#target-sub\">headed</a>"),
        "the linked heading anchors the link: {body}"
    );
    assert!(
        body.contains("<a href=\"/documents/q-a\">amp</a>"),
        "a target whose file name carries an ampersand opens its page: {body}"
    );
    assert!(
        !body.contains("[amp](Q&amp;A.md)"),
        "the escaped ampersand target is never left literal: {body}"
    );
    assert!(
        body.contains("[plain](other.txt)"),
        "a non-imported file stays text: {body}"
    );
    assert!(body.contains("[absent](missing.md)"), "{body}");
}

#[tokio::test]
async fn reading_view_marks_a_page_imported_as_written_and_the_catalog_does_not() {
    let serving = Serving::new("tc036", false, |docs, db, knowledge| {
        std::fs::write(
            docs.join("private-note.md"),
            "# Private note\napi_key = \"supersecretvalue123456789\"\n",
        )
        .unwrap();
        import_from(&docs.join("private-note.md"), db, knowledge, false);
        std::fs::write(docs.join("plain.md"), "# Plain note\nplain body\n").unwrap();
        import_from(&docs.join("plain.md"), db, knowledge, true);
    });
    let (status, body) = serving.get("/documents/private-note").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body.contains("Imported as written (--no-redact): not redacted"),
        "{body}"
    );
    assert!(
        body.contains("supersecretvalue123456789"),
        "as written keeps the text: {body}"
    );
    let (status, body) = serving.get("/documents/plain").await;
    assert_eq!(status, StatusCode::OK);
    assert!(!body.contains("Imported as written"), "{body}");

    let (_, catalog) = serving.get("/wiki").await;
    assert!(!catalog.contains("Imported as written"), "{catalog}");
    assert!(
        !catalog.contains("[REDACTED"),
        "no redaction count in the list: {catalog}"
    );
    assert!(
        catalog.contains("Private note") && catalog.contains("Plain note"),
        "{catalog}"
    );
}

#[tokio::test]
async fn reading_view_shows_document_markup_as_text_and_never_runs_it() {
    let doc = "# Markup Note\n<script>alert(1)</script>\n<img src=\"https://outside.example/x.png\">\n<style>body{color:red}</style>\n<div onclick=\"evil()\">click</div>\n[bad](javascript:alert(1)) [data](data:text/html,x) [proto](//evil.example/x) [good](https://ok.example)\n";
    let serving = Serving::with_texts("tc079", &[("markup-note.md", doc)], false);
    let (status, body) = serving.get("/documents/markup-note").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.contains("<script>alert"), "{body}");
    assert!(!body.contains("<img "), "{body}");
    assert!(!body.contains("<style>"), "{body}");
    assert!(!body.contains("<div onclick"), "{body}");
    assert!(
        body.contains("&lt;script&gt;"),
        "markup shows as text: {body}"
    );
    assert!(!body.contains("href=\"javascript"), "{body}");
    assert!(!body.contains("href=\"data:"), "{body}");
    assert!(!body.contains("href=\"//evil"), "{body}");
    assert!(
        body.contains("<a href=\"https://ok.example\">good</a>"),
        "{body}"
    );

    let (_, catalog) = serving.get("/wiki").await;
    assert!(!catalog.contains("<script>alert"), "{catalog}");
    assert!(!catalog.contains("<img src="), "{catalog}");
    assert!(!catalog.contains("<style>"), "{catalog}");
    assert!(catalog.contains("Markup Note"), "{catalog}");
    assert!(
        catalog.contains("&lt;script&gt;"),
        "the catalog shows it as text too: {catalog}"
    );
}

#[tokio::test]
async fn dashboard_gains_only_read_routes() {
    let serving = Serving::with_texts("tc085", &[("notes.md", "# Notes\nreadable body\n")], true);
    let (status, body) = serving.get("/documents/notes").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for uri in [
        "/documents/notes",
        "/documents/missing",
        "/wiki",
        "/wiki?q=body",
    ] {
        let (status, _) = serving.post(uri).await;
        assert_eq!(
            status,
            StatusCode::METHOD_NOT_ALLOWED,
            "POST {uri} is refused"
        );
    }
    let (status, _) = serving
        .send(
            Request::builder()
                .method("POST")
                .uri("/settings/save")
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::from("CAIRN_TELEMETRY=off"))
                .unwrap(),
        )
        .await;
    assert_ne!(
        status,
        StatusCode::METHOD_NOT_ALLOWED,
        "settings keeps its write route"
    );
}

#[tokio::test]
async fn dashboard_requests_never_change_a_document_page() {
    let serving = Serving::with_texts(
        "tc087",
        &[
            ("one.md", "# One\nshared marker body\n## Sub\nsub body\n"),
            ("two.md", "# Two\nshared marker body two\n"),
        ],
        true,
    );
    let snapshot = || -> String {
        let mut pages: Vec<(PathBuf, usize)> = Vec::new();
        collect_files(&serving.knowledge.join("wiki/documents"), &mut pages);
        pages.sort();
        let text: String = pages
            .iter()
            .map(|(path, size)| format!("{}:{size}", path.to_string_lossy()))
            .collect();
        let conn = rusqlite::Connection::open(&serving.db).unwrap();
        let vectors: String = conn
            .prepare(
                "SELECT doc_id, passage_index, model, dim FROM document_embeddings \
                 ORDER BY doc_id, passage_index, model",
            )
            .unwrap()
            .query_map([], |row| {
                Ok(format!(
                    "{} {} {} {}",
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?
                ))
            })
            .unwrap()
            .map(|row| row.unwrap())
            .collect::<Vec<_>>()
            .join(",");
        format!("{text}|{vectors}")
    };
    let before = snapshot();
    let _ = serving.get("/wiki").await;
    let _ = serving.get("/wiki?q=marker").await;
    let _ = serving.get_hx("/wiki?q=marker").await;
    let _ = serving.get("/documents/one").await;
    let _ = serving.get("/documents/one?passage=1").await;
    let _ = serving.get("/documents/missing").await;
    let _ = serving.post("/documents/one").await;
    let _ = serving.post("/wiki").await;
    let after = snapshot();
    assert_eq!(
        before, after,
        "no request changed a page, passage or vector"
    );
}

fn collect_files(dir: &Path, out: &mut Vec<(PathBuf, usize)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, out);
        } else {
            let size = std::fs::metadata(&path)
                .map(|m| m.len() as usize)
                .unwrap_or(0);
            out.push((path, size));
        }
    }
}

#[tokio::test]
async fn reading_view_keeps_landmarks_one_level_one_heading_and_text_marks() {
    let serving = Serving::new("tc097", false, |docs, db, knowledge| {
        std::fs::write(
            docs.join("written.md"),
            "# Written\nwritten body\n## Part\npart body\n",
        )
        .unwrap();
        import_from(&docs.join("written.md"), db, knowledge, false);
    });
    let (_, catalog) = serving.get("/wiki").await;
    assert!(
        catalog.contains("<main class=\"site-main\""),
        "the catalog sits in the main landmark"
    );
    assert!(
        catalog.contains("Documents <span class=\"muted\">(1)</span>"),
        "{catalog}"
    );

    let (_, results) = serving.get_hx("/wiki?q=written").await;
    let link = hrefs(&results, "/documents/")
        .first()
        .expect("a result exists")
        .clone();
    let (status, body) = serving.get(&link).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body.contains("<main class=\"site-main\""),
        "the reading view sits in the main landmark"
    );
    assert!(body.contains("aria-label=\"Breadcrumb\""), "{body}");
    let toc_at = body
        .find("aria-label=\"On this page\"")
        .expect("contents landmark");
    let article_at = body.find("doc-article").expect("article");
    assert!(
        toc_at < article_at,
        "the contents precedes the document: {body}"
    );
    assert!(
        body.contains("href=\"#part\"") && body.contains(">Part</a>"),
        "entries are links: {body}"
    );
    assert_eq!(
        count(&body, "<h1"),
        1,
        "exactly one level-1 heading: {body}"
    );
    assert!(
        body.contains("Imported as written (--no-redact): not redacted"),
        "the mark is text: {body}"
    );
    assert!(
        body.contains("doc-passage is-matched") && body.contains("Matched passage"),
        "the opened passage is marked and labelled in words: {body}"
    );
}

#[tokio::test]
async fn reading_view_offers_real_keyboard_operable_controls_and_no_colour_only_state() {
    let serving = Serving::new("tc098", false, |docs, db, knowledge| {
        std::fs::write(
            docs.join("written.md"),
            "# Written\nwritten body\n## Part\npart body\n",
        )
        .unwrap();
        import_from(&docs.join("written.md"), db, knowledge, false);
        std::fs::write(docs.join("plain.md"), "# Plain\nplain body\n").unwrap();
        import_from(&docs.join("plain.md"), db, knowledge, true);
    });
    for uri in [
        "/documents/written",
        "/documents/plain",
        "/documents/written?passage=0",
    ] {
        let (status, body) = serving.get(uri).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(
            every_anchor_has_href(&body),
            "every anchor of {uri} carries a destination: {body}"
        );
        if uri.contains("written") {
            assert!(body.contains("<details class=\"doc-contents\">"), "{body}");
        }
        assert_eq!(
            body.contains("Imported as written"),
            uri.contains("written"),
            "the as-written mark is text, not colour: {body}"
        );
        if uri.contains("passage") {
            assert!(
                body.contains("tabindex=\"-1\"") && body.contains("Matched passage"),
                "the marked passage takes focus and carries its label in words: {body}"
            );
        }
    }
}

#[tokio::test]
async fn reading_view_docks_the_contents_to_the_page_scroller() {
    let serving = Serving::with_texts(
        "tcfui01",
        &[("guide.md", "# Guide\nintro\n## Part\npart body\n")],
        false,
    );
    let (_, body) = serving.get("/documents/guide").await;
    let panel_at = body
        .find("class=\"panel panel-doc-view\"")
        .expect("the reading view's panel opts out of its own overflow");
    let nav_at = body
        .find("aria-label=\"On this page\"")
        .expect("contents landmark");
    assert!(
        panel_at < nav_at,
        "the contents docks inside that panel: {body}"
    );
    let (status, css) = serving.get("/static/app.css").await;
    assert_eq!(status, StatusCode::OK, "{css}");
    assert!(
        css.contains(".panel-doc-view {\n  overflow-x: visible;\n}"),
        "the panel stops being the sticky nav's scroll container, so the page scrolls it in view: {css}"
    );
    assert!(
        css.contains(
            ".doc-toc {\n    grid-column: 2;\n    grid-row: 1;\n    position: sticky;\n    top: calc(var(--topbar-h) + 1.25rem);\n  }"
        ),
        "the wide docked-contents rule stays: {css}"
    );
}

#[tokio::test]
async fn catalog_without_documents_differs_only_by_documents_and_search_wording() {
    let serving = Serving::with_texts("tc102", &[], true);
    let (_, body) = serving.get("/wiki").await;
    assert!(body.contains(">yarl</a>"), "grouped by repo: {body}");
    assert!(
        body.contains("Page</th>") && body.contains("State</th>"),
        "{body}"
    );
    assert!(
        body.contains("badge-"),
        "the state links in their row: {body}"
    );
    assert!(
        body.contains("placeholder=\"Search pages and documents by title or meaning\""),
        "{body}"
    );
    assert!(
        body.contains("<button type=\"submit\">Search</button>"),
        "{body}"
    );
    assert!(
        body.contains("Documents <span class=\"muted\">(0)</span>"),
        "{body}"
    );
    assert!(
        body.contains(
            "No documents imported yet — import some with <code>cairn wiki import PATH</code>."
        ),
        "{body}"
    );

    let (_, body) = serving.get("/wiki?q=nomatch").await;
    assert!(
        body.contains("No wiki pages match the current filters"),
        "{body}"
    );

    for uri in ["/wiki?repo=yarl", "/wiki?state=planned"] {
        let (_, body) = serving.get(uri).await;
        assert!(
            !body.contains("Documents <span"),
            "the Documents section hides while {uri} narrows the pages: {body}"
        );
    }

    let (status, body) = serving.get("/knowledge").await;
    assert_eq!(
        status,
        StatusCode::OK,
        "another view reads as before: {body}"
    );
    assert!(body.contains("<h1>Knowledge</h1>"), "{body}");
}
