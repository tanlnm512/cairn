// F4
//! Compatibility gates: existing pipelines never touch document pages, the
//! references document the surface, reads stay inside the document area, and a
//! workspace without documents reads as before (FR-027 to FR-029, NFR-002, NFR-010).

use std::path::Path;

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use cairn_daemon::tools::{ToolCtx, dispatch};
use common::DocFixture;
use serde_json::json;
use tower::ServiceExt;

/// The repository source the build indexes.
const REPO_SOURCE: &str = "def entry():\n    helper()\n\n\ndef helper():\n    return 1\n";

/// Build the fixture workspace's `repo` directory into its store.
fn build_repo(fx: &DocFixture) {
    let repo = fx.ws.join("repo");
    std::fs::create_dir_all(repo.join(".git")).expect("repo marker");
    let lib = repo.join("lib");
    std::fs::create_dir_all(&lib).expect("lib dir");
    std::fs::write(lib.join("mod.py"), REPO_SOURCE).expect("source");
    let ws = fx.ws.to_str().expect("utf8 ws");
    let run = fx.run(&[], &["index", "--workspace", ws, "--db", &fx.db]);
    assert!(run.ok(), "build failed: {}", run.report());
}

/// One promoted page at `wiki/pages/{repo}/{id}.md` plus its manifest row.
fn seed_generated_page(knowledge: &Path, repo: &str, id: &str) {
    let dir = knowledge.join("wiki/pages").join(repo);
    std::fs::create_dir_all(&dir).expect("pages dir");
    std::fs::write(
        dir.join(format!("{id}.md")),
        "---\ntype: Wiki-Article\ntitle: Overview\n---\n# Overview\n\nGenerated permeate prose.\n",
    )
    .expect("page file");
    std::fs::create_dir_all(knowledge.join("_wiki")).expect("manifest dir");
    std::fs::write(
        knowledge.join("_wiki/manifest.json"),
        format!(
            r#"{{"schema": "cairn-wiki-manifest-3", "pages": {{"{repo}/{id}": {{"title": "Overview", "description": "d", "input_hash": "h", "seeds": {{"symbols": ["entry"]}}}}}}}}"#
        ),
    )
    .expect("manifest");
}

/// An OKF concept file at `rel` inside the bundle with the given frontmatter.
fn seed_concept(knowledge: &Path, rel: &str, front: &str, body: &str) {
    let path = knowledge.join(rel);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("concept dir");
    std::fs::write(path, format!("---\n{front}---\n\n{body}\n")).expect("concept file");
}

/// The `(source, id, title)` of each `cairn search --scope docs --json` hit for `query`.
fn docs_hits(fx: &DocFixture, env: &[(&str, &str)], query: &str) -> Vec<[String; 3]> {
    fx.search_docs(env, query, &[])
        .hits()
        .iter()
        .map(|hit| ["source", "id", "title"].map(|key| hit[key].as_str().unwrap_or("").to_string()))
        .collect()
}

#[test]
fn import_again_beside_a_leftover_wiki_page_leaves_document_pages_unchanged() {
    let fx = DocFixture::new("compat-leftover-page");
    fx.write("alpha.md", b"# Alpha\n\nalpha document body\n");
    fx.write("beta.md", b"# Beta\n\nbeta document body\n");
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    let alpha = fx.page_file("wiki/documents/alpha");
    let beta = fx.page_file("wiki/documents/beta");
    let alpha_before = std::fs::read(&alpha).expect("alpha page");
    let beta_before = std::fs::read(&beta).expect("beta page");
    seed_generated_page(&fx.knowledge_path(), "yarl", "overview");

    assert_eq!(fx.document_pages().pages, 2);

    assert_eq!(std::fs::read(&alpha).expect("alpha page"), alpha_before);
    assert_eq!(std::fs::read(&beta).expect("beta page"), beta_before);
    let run = fx.wiki(&[], &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("unchanged  alpha.md  page wiki/documents/alpha"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("unchanged  beta.md  page wiki/documents/beta"),
        "{}",
        run.stdout
    );
}

#[test]
fn knowledge_commands_keep_document_pages_apart_from_knowledge_documents() {
    let fx = DocFixture::new("compat-knowledge-cmds");
    fx.write("doc.md", b"# Doc\n\nzephyrword lives here\n");
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    seed_concept(
        &fx.knowledge_path(),
        "knowledge/notes/note.md",
        "type: Knowledge-note\ntitle: Widget notes\ndoc_status: active\n",
        "ledgerline widget notes\n",
    );
    let env = [("CAIRN_KNOWLEDGE", fx.knowledge.as_str())];

    let run = fx.run(&env, &["knowledge", "list", "--db", &fx.db]);
    assert!(run.ok(), "{}", run.report());
    assert_eq!(
        run.stdout,
        "  [active] Widget notes  (knowledge/notes/note)\n  [page] Doc  (wiki/documents/doc)\n"
    );

    let hits = docs_hits(&fx, &env, "zephyrword");
    assert!(!hits.is_empty(), "the document's passage is found");
    assert!(
        hits.iter().all(|[source, ..]| source == "passage"),
        "a document page is never a knowledge document: {hits:?}"
    );

    let run = fx.wiki(&[], &["knowledge", "show", "wiki/documents/doc"]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains("zephyrword lives here"),
        "{}",
        run.stdout
    );
    let pages = fx.document_pages();
    assert_eq!((pages.pages, pages.passages), (1, 1));
}

#[test]
fn knowledge_refuses_wrong_ids_with_one_line() {
    let fx = DocFixture::new("compat-wrong-ids");
    fx.write("doc.md", b"# Doc\n\nzephyrword lives here\n");
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    let knowledge = fx.knowledge_path();
    seed_concept(
        &knowledge,
        "knowledge/notes/note.md",
        "type: Knowledge-note\ntitle: Widget notes\ndoc_status: active\n",
        "widget notes\n",
    );
    seed_concept(
        &knowledge,
        "memory/tribal/secret.md",
        "type: TribalMemory\ntitle: Tribal secret\n",
        "hiddenword prose\n",
    );
    seed_concept(
        &knowledge,
        "compass/alpha.md",
        "type: Compass\ntitle: Compass secret\n",
        "hiddenword prose\n",
    );
    seed_concept(
        &knowledge,
        "_tasks/task-1.md",
        "type: Task\ntitle: Task secret\n",
        "hiddenword prose\n",
    );
    let files = || {
        let bundle = cairn_query::tools_km::Bundle::new(&knowledge);
        bundle
            .list_concepts(None)
            .into_iter()
            .map(|id| {
                let bytes = std::fs::read(knowledge.join(format!("{id}.md"))).expect("concept");
                (id, bytes)
            })
            .collect::<Vec<_>>()
    };
    let before = files();
    let env = [("CAIRN_KNOWLEDGE", fx.knowledge.as_str())];
    let refused = |args: &[&str], line: &str| {
        let run = fx.run(&env, args);
        assert_eq!(run.code, Some(1), "{args:?}: {}", run.report());
        assert!(run.stdout.is_empty(), "{args:?}: {}", run.stdout);
        assert_eq!(run.stderr.trim_end(), format!("Error: {line}"), "{args:?}");
    };
    let show = |id: &str, line: &str| refused(&["knowledge", "show", id, "--db", &fx.db], line);
    let remove = |id: &str, line: &str| refused(&["knowledge", "remove", id, "--db", &fx.db], line);

    for id in [
        "wiki/documents/ghost",
        "wiki/documents/../../memory/tribal/secret",
        "wiki/documents/../../compass/alpha",
    ] {
        let line = format!("no document page with id '{id}'.");
        show(id, &line);
        remove(id, &line);
    }
    for id in ["ghost", "doc", "note", "knowledge/notes/ghost"] {
        show(
            id,
            &format!(
                "Unknown knowledge document: '{id}'. Run `cairn knowledge list` for stored doc ids."
            ),
        );
        remove(id, &format!("Not found: '{id}'."));
    }
    let no_folder = fx.run(
        &[("CAIRN_KNOWLEDGE", "no-such-folder")],
        &["knowledge", "show", "ghost", "--db", &fx.db],
    );
    assert_eq!(no_folder.code, Some(1), "{}", no_folder.report());
    assert_eq!(
        no_folder.stderr.trim_end(),
        "Error: Unknown knowledge document: 'ghost'. Run `cairn knowledge list` for stored doc ids."
    );
    for (id, resolved) in [
        ("memory/tribal/secret", "memory/tribal/secret"),
        ("compass/alpha", "compass/alpha"),
        ("_tasks/task-1", "_tasks/task-1"),
        ("knowledge/../memory/tribal/secret", "memory/tribal/secret"),
    ] {
        let line = format!(
            "Refused: '{id}' resolves to '{resolved}', outside the knowledge/ namespace. The knowledge store only manages knowledge/ concepts (compass/wiki/memory documents cannot be modified or deleted through it)."
        );
        show(id, &line);
        remove(id, &line);
    }
    let page = "wiki/documents/doc";
    let line = format!(
        "Refused: '{page}' resolves to '{page}', outside the knowledge/ namespace. The knowledge store only manages knowledge/ concepts (compass/wiki/memory documents cannot be modified or deleted through it)."
    );
    refused(&["knowledge", "status", page, "archived"], &line);
    refused(&["knowledge", "chain", page, "--db", &fx.db], &line);

    assert_eq!(files(), before, "nothing may change");
    let pages = fx.document_pages();
    assert_eq!((pages.pages, pages.passages), (1, 1));
}

#[test]
fn document_pages_pass_validate_are_never_stale_and_are_counted_by_status() {
    let fx = DocFixture::new("compat-validate");
    build_repo(&fx);
    fx.write(
        "cites.md",
        b"# Cites\n\nsee `no_such_file.py` and `phantom_symbol()` for details\n",
    );
    fx.write(
        "plain.md",
        b"# Plain\n\n`also_missing_symbol()` appears here too\n",
    );
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());

    let run = fx.run(&[], &["validate", "--knowledge", &fx.knowledge]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains("is conformant (0 errors)."),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("wiki/documents"), "{}", run.stdout);

    for mark in ["", "--mark"] {
        let mut args = vec![
            "validate-paths",
            "--db",
            fx.db.as_str(),
            "--knowledge",
            fx.knowledge.as_str(),
        ];
        args.extend(mark.split_whitespace());
        let run = fx.run(&[], &args);
        assert!(run.ok(), "{}", run.report());
        assert!(
            run.stdout
                .contains("All concepts have valid references (0 stale)."),
            "{}",
            run.stdout
        );
        assert!(!run.stdout.contains("wiki/documents"), "{}", run.stdout);
    }
    for page in ["wiki/documents/cites", "wiki/documents/plain"] {
        let text = std::fs::read_to_string(fx.page_file(page)).expect("page file");
        assert!(!text.contains("stale: true"), "{page}: {text}");
    }

    let run = fx.status();
    assert!(run.ok(), "{}", run.report());
    assert!(run.has_documents_row(2), "{}", run.stdout);
}

#[test]
fn references_document_the_commands_tools_and_change_log() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let cli_reference =
        std::fs::read_to_string(root.join("docs/cli-reference.md")).expect("cli reference");
    for command in [
        "cairn knowledge import",
        "cairn knowledge show",
        "cairn knowledge remove",
    ] {
        assert!(cli_reference.contains(command), "{command} missing");
    }
    let mcp_tools =
        std::fs::read_to_string(root.join("docs/mcp-tools.md")).expect("mcp tools reference");
    for tool in ["`search`", "`wiki_read`"] {
        assert!(mcp_tools.contains(tool), "{tool} missing");
    }
    assert!(mcp_tools.contains("18 tools"), "the tool count is stale");
    let changelog = std::fs::read_to_string(root.join("CHANGELOG.md")).expect("changelog");
    assert!(
        changelog.contains("`cairn wiki import PATH` brings documents into the wiki"),
        "the change log does not record the feature"
    );
}

#[tokio::test]
async fn reading_requests_answer_only_pages_inside_the_document_area() {
    let fx = DocFixture::new("compat-read-area");
    fx.write("doc.md", b"# Doc\n\ncaldera prose marker\n");
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["knowledge", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    let knowledge = fx.knowledge_path();
    seed_concept(
        &knowledge,
        "compass/alpha.md",
        "type: Compass\ntitle: Compass alpha\n",
        "compass hidden prose\n",
    );
    seed_concept(
        &knowledge,
        "memory/tribal/note.md",
        "type: TribalMemory\ntitle: Tribal note\n",
        "tribal hidden prose\n",
    );
    seed_concept(
        &knowledge,
        "_tasks/task-1.md",
        "type: Task\ntitle: Task one\n",
        "task hidden prose\n",
    );
    let outside = ["compass/alpha", "_tasks/task-1"];
    let climbing = [
        "wiki/documents/../../memory/tribal/note",
        "wiki/documents/../../compass/alpha",
    ];
    let absolute = knowledge.join("memory/tribal/note");
    let absolute = absolute.to_str().expect("utf8 absolute path");
    let secrets = [
        "tribal hidden prose",
        "compass hidden prose",
        "task hidden prose",
    ];

    let unknown_pages = climbing.map(|id| (id, format!("no document page with id '{id}'")));
    let refused_entries = outside.map(|id| (id, format!("Refused: '{id}' resolves to '{id}'")));
    for (id, line) in unknown_pages.into_iter().chain(refused_entries) {
        let run = fx.wiki(&[], &["knowledge", "show", id]);
        assert_eq!(run.code, Some(1), "{id}: {}", run.report());
        assert!(run.stderr.contains(&line), "{id}: {}", run.report());
        assert!(run.stdout.is_empty(), "{id}: {}", run.stdout);
        for secret in secrets {
            assert!(!run.stderr.contains(secret), "{id}: {}", run.stderr);
        }
    }
    let run = fx.wiki(&[], &["knowledge", "show", absolute]);
    assert_eq!(run.code, Some(1), "{}", run.report());
    assert!(run.stdout.is_empty(), "{}", run.stdout);

    let ctx = ToolCtx::new(Path::new(&fx.db), &fx.ws, Path::new(&fx.knowledge), true);
    let read_answer = |page: &str| {
        let result = dispatch(&ctx, "wiki_read", &json!({ "page": page }));
        result.unwrap_or_else(|failure| format!("tool failure: {}", failure.0))
    };
    for id in outside.iter().chain(climbing.iter()) {
        let answer = read_answer(id);
        assert!(
            answer.contains(&format!("No document page found for '{id}'")),
            "{id}: {answer}"
        );
        for secret in secrets {
            assert!(!answer.contains(secret), "{id}: {answer}");
        }
    }
    let answer = read_answer(absolute);
    assert!(answer.contains("No document page found for"), "{answer}");

    let app = cairn_cli::dashboard::router(cairn_cli::dashboard::AppState::new(
        Some(fx.db.clone()),
        Some(fx.knowledge.clone()),
    ));
    for suffix in outside.iter().chain(climbing.iter()) {
        let uri = format!("/documents/{suffix}");
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(&uri)
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{uri}");
        let body = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("body");
        let body = String::from_utf8_lossy(&body);
        assert!(body.contains("Document not found"), "{uri}: {body}");
        for secret in secrets {
            assert!(!body.contains(secret), "{uri}: {body}");
        }
    }
}

#[test]
fn commands_in_a_workspace_without_documents_read_as_before() {
    let fx = DocFixture::new("compat-no-docs");
    build_repo(&fx);
    seed_generated_page(&fx.knowledge_path(), "yarl", "overview");
    seed_concept(
        &fx.knowledge_path(),
        "knowledge/notes/note.md",
        "type: Knowledge-note\ntitle: Widget notes\ndoc_status: active\n",
        "ledgerline widget notes\n",
    );
    let env = [("CAIRN_KNOWLEDGE", fx.knowledge.as_str())];

    let answer = fx.search_docs(&[], "permeate", &[]);
    assert!(answer.passages("id").is_empty(), "{}", answer.run.stdout);
    assert!(
        answer
            .notes()
            .iter()
            .all(|note| !note.contains("docs layer")),
        "{}",
        answer.run.stdout
    );
    let answer = fx.search_docs(&[], "zzznothing", &[]);
    assert!(answer.hits().is_empty(), "{}", answer.run.stdout);

    let run = fx.status();
    assert!(run.ok(), "{}", run.report());
    assert!(run.has_documents_row(0), "{}", run.stdout);

    let hits = docs_hits(&fx, &env, "ledgerline");
    assert!(
        hits.iter()
            .any(|[source, _, title]| source == "knowledge" && title == "Widget notes"),
        "{hits:?}"
    );
    assert!(
        hits.iter().all(|[_, id, _]| !id.contains("wiki/documents")),
        "{hits:?}"
    );
    let run = fx.run(&env, &["knowledge", "list"]);
    assert!(run.ok(), "{}", run.report());
    assert!(run.stdout.contains("Widget notes"), "{}", run.stdout);
    assert!(!run.stdout.contains("wiki/documents"), "{}", run.stdout);
}
