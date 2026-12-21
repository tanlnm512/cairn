// F4
//! Compatibility gates: existing pipelines never touch document pages, the
//! references document the surface, reads stay inside the document area, and a
//! workspace without documents reads as before (FR-027 to FR-029, NFR-002, NFR-010).

use std::path::Path;

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use cairn_daemon::tools::{ToolCtx, dispatch};
use common::{DocFixture, Run, run_cairn};
use serde_json::json;
use tower::ServiceExt;

/// The repository source the build indexes, so the wiki plan has code pages.
const REPO_SOURCE: &str = "def entry():\n    helper()\n\n\ndef helper():\n    return 1\n";

/// Build the fixture workspace's `repo` directory into its store.
fn build_repo(fx: &DocFixture) {
    let repo = fx.ws.join("repo");
    std::fs::create_dir_all(repo.join(".git")).expect("repo marker");
    let lib = repo.join("lib");
    std::fs::create_dir_all(&lib).expect("lib dir");
    std::fs::write(lib.join("mod.py"), REPO_SOURCE).expect("source");
    let ws = fx.ws.to_str().expect("utf8 ws");
    let run = fx.run(&[], &["build", "--workspace", ws, "--db", &fx.db]);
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

/// Run a wiki command that takes `--knowledge` but no `--db` (retry, export,
/// enrich); the store still resolves through `CAIRN_DB`.
fn wiki_knowledge_only(fx: &DocFixture, args: &[&str]) -> Run {
    let mut all = args.to_vec();
    all.extend_from_slice(&["--knowledge", fx.knowledge.as_str()]);
    run_cairn(
        &fx.home,
        Some(&fx.ws),
        &[("CAIRN_DB", fx.db.as_str())],
        &all,
        None,
    )
}

#[test]
fn wiki_commands_neither_list_nor_change_document_pages() {
    let fx = DocFixture::new("compat-wiki-cmds");
    build_repo(&fx);
    fx.write("alpha.md", b"# Alpha\n\nalpha document body\n");
    fx.write("beta.md", b"# Beta\n\nbeta document body\n");
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["wiki", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    let alpha = fx.page_file("wiki/documents/alpha");
    let beta = fx.page_file("wiki/documents/beta");
    let alpha_before = std::fs::read(&alpha).expect("alpha page");
    let beta_before = std::fs::read(&beta).expect("beta page");
    seed_generated_page(&fx.knowledge_path(), "yarl", "overview");

    let run = fx.status();
    assert!(run.ok(), "{}", run.report());
    assert!(run.stdout.contains("Wiki pages: 1"), "{}", run.stdout);
    assert!(run.stdout.contains("promoted=1"), "{}", run.stdout);
    assert!(run.stdout.contains("Document pages: 2"), "{}", run.stdout);
    assert!(!run.stdout.contains("  wiki/documents/"), "{}", run.stdout);

    let export_dir = fx.ws.join("export-out");
    let run = wiki_knowledge_only(
        &fx,
        &[
            "wiki",
            "export",
            "--dir",
            export_dir.to_str().expect("utf8 export dir"),
            "--force",
        ],
    );
    assert!(run.ok(), "{}", run.report());
    assert_eq!(
        run.stdout.trim(),
        format!("Exported 1 page(s) to {}", export_dir.display())
    );
    let exported = std::fs::read_dir(export_dir.join("yarl")).expect("exported dir");
    assert_eq!(exported.count(), 1, "the generated page alone is exported");
    assert!(!export_dir.join("wiki").exists(), "{}", run.stdout);

    let run = wiki_knowledge_only(&fx, &["wiki", "retry"]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout
            .contains("Nothing to retry: no failed wiki pages."),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("wiki/documents"), "{}", run.stdout);

    let run = wiki_knowledge_only(&fx, &["wiki", "enrich", "--all"]);
    assert!(run.ok(), "{}", run.report());
    assert!(run.stdout.contains("yarl/overview"), "{}", run.stdout);
    assert!(!run.stdout.contains("wiki/documents"), "{}", run.stdout);
    let tasks = std::fs::read_dir(fx.knowledge_path().join("_tasks")).expect("tasks dir");
    for task in tasks.flatten() {
        let text = std::fs::read_to_string(task.path()).expect("task file");
        assert!(!text.contains("wiki/documents"), "{}", text);
    }

    let run = fx.wiki(&[], &["wiki", "generate", "--dry-run"]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains("(dry-run; not written)"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("Dry-run: examined 1 wiki concept(s); wrote nothing."),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("wiki/documents"), "{}", run.stdout);

    assert_eq!(std::fs::read(&alpha).expect("alpha page"), alpha_before);
    assert_eq!(std::fs::read(&beta).expect("beta page"), beta_before);
    let run = fx.wiki(&[], &["wiki", "import", docs]);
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
fn knowledge_commands_neither_list_nor_change_document_pages() {
    let fx = DocFixture::new("compat-knowledge-cmds");
    fx.write("doc.md", b"# Doc\n\nzephyrword lives here\n");
    let docs = fx.docs.to_str().expect("docs");
    let run = fx.wiki(&[], &["wiki", "import", docs]);
    assert!(run.ok(), "{}", run.report());
    seed_concept(
        &fx.knowledge_path(),
        "knowledge/notes/note.md",
        "type: Knowledge-note\ntitle: Widget notes\ndoc_status: active\n",
        "ledgerline widget notes\n",
    );
    let env = [("CAIRN_KNOWLEDGE", fx.knowledge.as_str())];

    let run = fx.run(&env, &["knowledge", "list"]);
    assert!(run.ok(), "{}", run.report());
    assert!(run.stdout.contains("Widget notes"), "{}", run.stdout);
    assert!(!run.stdout.contains("wiki/documents"), "{}", run.stdout);
    assert!(!run.stdout.contains("Doc"), "{}", run.stdout);

    let hits = docs_hits(&fx, &env, "zephyrword");
    assert!(!hits.is_empty(), "the document's passage is found");
    assert!(
        hits.iter().all(|[source, ..]| source == "passage"),
        "a document page is never a knowledge document: {hits:?}"
    );

    let run = fx.run(
        &env,
        &["knowledge", "remove", "wiki/documents/doc", "--db", &fx.db],
    );
    assert_eq!(run.code, Some(1), "{}", run.report());
    assert!(
        run.stderr.contains("Refused: 'wiki/documents/doc'"),
        "{}",
        run.stderr
    );

    let run = fx.wiki(&[], &["wiki", "show", "wiki/documents/doc"]);
    assert!(run.ok(), "{}", run.report());
    assert!(
        run.stdout.contains("zephyrword lives here"),
        "{}",
        run.stdout
    );
    let run = fx.status();
    assert!(run.ok(), "{}", run.report());
    assert!(run.stdout.contains("Document pages: 1"), "{}", run.stdout);
    assert!(run.stdout.contains("passages=1"), "{}", run.stdout);
}

#[test]
fn document_pages_pass_validate_are_never_stale_and_count_as_wiki() {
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
    let run = fx.wiki(&[], &["wiki", "import", docs]);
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

    let run = fx.run(
        &[],
        &["status", "--db", &fx.db, "--knowledge", &fx.knowledge],
    );
    assert!(run.ok(), "{}", run.report());
    assert!(run.stdout.contains("2 articles"), "{}", run.stdout);
}

#[test]
fn references_document_the_commands_tools_and_change_log() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let cli_reference =
        std::fs::read_to_string(root.join("docs/cli-reference.md")).expect("cli reference");
    for command in ["cairn wiki import", "cairn wiki show", "cairn wiki remove"] {
        assert!(cli_reference.contains(command), "{command} missing");
    }
    let mcp_tools =
        std::fs::read_to_string(root.join("docs/mcp-tools.md")).expect("mcp tools reference");
    for tool in ["`search`", "`wiki_read`"] {
        assert!(mcp_tools.contains(tool), "{tool} missing");
    }
    assert!(mcp_tools.contains("19 tools"), "the tool count is stale");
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
    let run = fx.wiki(&[], &["wiki", "import", docs]);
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

    for id in outside.iter().chain(climbing.iter()) {
        let run = fx.wiki(&[], &["wiki", "show", id]);
        assert_eq!(run.code, Some(1), "{id}: {}", run.report());
        assert!(
            run.stderr
                .contains(&format!("no document page with id '{id}'")),
            "{id}: {}",
            run.report()
        );
        assert!(run.stdout.is_empty(), "{id}: {}", run.stdout);
    }
    let run = fx.wiki(&[], &["wiki", "show", absolute]);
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
    let ids: Vec<&str> = answer
        .hits()
        .iter()
        .filter_map(|hit| hit["id"].as_str())
        .collect();
    assert_eq!(
        ids,
        ["wiki:wiki/pages/yarl/overview"],
        "{}",
        answer.run.stdout
    );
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
    assert!(run.stdout.contains("Wiki pages: 1"), "{}", run.stdout);
    assert!(!run.stdout.contains("Document pages"), "{}", run.stdout);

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
