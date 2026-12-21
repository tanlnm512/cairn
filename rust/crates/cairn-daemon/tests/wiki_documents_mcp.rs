// F8
//! MCP document reads: wiki_read answers over the wire, search finds imported
//! passages only in the docs layer, and no call changes a page.

use std::collections::BTreeMap;
use std::net::SocketAddr;

use cairn_daemon::server::{self, DaemonConfig};
use cairn_query::tools_documents::import::{ImportRequest, import_documents};
use common::{McpClient, seeded_store};
use serde_json::{Value, json};

mod common;

fn import_source(workspace: &std::path::Path, name: &str, body: &str, redact: bool) {
    let docs = workspace.join("docs-src");
    std::fs::create_dir_all(&docs).expect("docs dir");
    std::fs::write(docs.join(name), body).expect("write source file");
    let request = ImportRequest {
        path: docs.join(name),
        db: workspace.join("nav-store.kg"),
        knowledge: workspace.join(".knowledge"),
        redact,
        dry_run: false,
    };
    let report = import_documents(&request, &mut |_| {}).expect("import succeeds");
    assert_eq!(report.created, 1, "the document imports as one page");
}

async fn serve(workspace: &std::path::Path) -> (SocketAddr, server::ServeHandle) {
    let mut config = DaemonConfig::for_store(workspace.join("nav-store.kg"));
    config.api_key = None;
    let bind: SocketAddr = "127.0.0.1:0".parse().expect("bind addr");
    server::serve_config(config, bind).await.expect("serve")
}

fn tool_text(client: &mut McpClient, tool: &str, args: Value) -> String {
    let message = client.call_tool(tool, args);
    let result = &message["result"];
    assert!(
        message.get("error").is_none() && result["isError"] == false,
        "{tool} errored: {message}"
    );
    result["content"][0]["text"]
        .as_str()
        .expect("text content")
        .to_string()
}

fn client_at(addr: SocketAddr) -> McpClient {
    let mut client = McpClient::connect(addr).expect("connect");
    client.initialize();
    client
}

#[test]
fn wiki_read_and_search_are_cataloged_read_only() {
    let catalog = cairn_daemon::tools::catalog();
    let tool_of = |name: &str| {
        catalog
            .iter()
            .find(|tool| tool.name.as_ref() == name)
            .unwrap_or_else(|| panic!("{name} cataloged"))
    };
    let read = tool_of("wiki_read");
    assert_eq!(
        read.description.as_deref(),
        Some(
            "Read an imported document page: its table of contents and text, or the text \
              of one section named by its heading path, as a search docs hit names them."
        )
    );
    for (tool, required) in [(read, &["page"][..]), (tool_of("search"), &["query"][..])] {
        let annotations = tool.annotations.as_ref().expect("annotations");
        assert_eq!(annotations.read_only_hint, Some(true), "{}", tool.name);
        assert_eq!(annotations.destructive_hint, Some(false), "{}", tool.name);
        assert_eq!(annotations.idempotent_hint, Some(true), "{}", tool.name);
        let required_names: Vec<&str> = tool.input_schema["required"]
            .as_array()
            .expect("required list")
            .iter()
            .map(|value| value.as_str().expect("required name"))
            .collect();
        assert_eq!(required_names, required, "{}", tool.name);
    }
    let read_props = read.input_schema.get("properties").expect("properties");
    assert_eq!(read_props["page"]["type"], "string");
    assert_eq!(read_props["section"]["type"], "string");
    assert!(
        read_props["section"].get("default").is_none(),
        "section stays optional without a default: {read_props}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn wiki_read_returns_a_page_or_one_section() {
    let temp = seeded_store("mcp-wiki-read-page");
    import_source(
        &temp.0,
        "guide.md",
        "# Assembly Guide\nintro paragraph under the title\n## Setup\nsetup steps live here\n\
         ## Usage\nusage notes live here\n",
        true,
    );
    let (addr, handle) = serve(&temp.0).await;
    let mut client = client_at(addr);

    let text = tool_text(
        &mut client,
        "wiki_read",
        json!({"page": "wiki/documents/guide"}),
    );
    assert!(text.starts_with("# Assembly Guide\nSource: "), "{text}");
    assert!(
        text.contains("(Markdown, 3 passages)\n\nContents:\n- Setup\n- Usage\n\n"),
        "{text}"
    );
    assert!(
        text.contains("## Setup\nsetup steps live here\n## Usage\nusage notes live here"),
        "{text}"
    );

    let section = tool_text(
        &mut client,
        "wiki_read",
        json!({"page": "wiki/documents/guide", "section": "Setup"}),
    );
    assert!(
        section.starts_with("# Assembly Guide > Setup\nSource: "),
        "{section}"
    );
    assert!(
        section.contains("(Markdown)\n\n## Setup\nsetup steps live here"),
        "{section}"
    );
    assert!(!section.contains("usage notes"), "{section}");

    drop(client);
    handle.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn wiki_read_names_what_exists_for_an_unknown_page_or_section() {
    let temp = seeded_store("mcp-wiki-read-missing");
    import_source(
        &temp.0,
        "guide.md",
        "# Assembly Guide\nintro paragraph under the title\n## Setup\nsetup steps live here\n\
         ## Usage\nusage notes live here\n",
        true,
    );
    let (addr, handle) = serve(&temp.0).await;
    let mut client = client_at(addr);

    let text = tool_text(
        &mut client,
        "wiki_read",
        json!({"page": "wiki/documents/ghost"}),
    );
    assert_eq!(
        text,
        "No document page found for 'wiki/documents/ghost'. \
         Use search with scope=docs to find document pages."
    );

    let text = tool_text(
        &mut client,
        "wiki_read",
        json!({"page": "wiki/documents/guide", "section": "Storage"}),
    );
    assert_eq!(
        text,
        "No section 'Storage' in document page 'wiki/documents/guide'. \
         Sections: Setup, Usage"
    );

    drop(client);
    handle.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn wiki_read_cuts_at_sixteen_thousand_characters_and_names_the_continuation() {
    let temp = seeded_store("mcp-wiki-read-cut");
    let body = format!(
        "## Early\n{}\n## Later\nlater body lives here\n",
        "w".repeat(16_400)
    );
    import_source(&temp.0, "long.md", &body, true);
    let (addr, handle) = serve(&temp.0).await;
    let mut client = client_at(addr);

    let text = tool_text(
        &mut client,
        "wiki_read",
        json!({"page": "wiki/documents/long"}),
    );
    assert!(text.contains("## Early"), "{text}");
    assert!(
        text.contains("[Cut at 16000 characters. Continue with section=\"Later\".]"),
        "{text}"
    );
    assert!(
        !text.contains("later body"),
        "text past the cut is not served: {}",
        text.len()
    );

    drop(client);
    handle.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn wiki_read_marks_a_page_imported_as_written_with_and_without_a_section() {
    let temp = seeded_store("mcp-wiki-read-as-written");
    import_source(
        &temp.0,
        "plain.md",
        "# Plain Notes\nnothing secret here\n## Detail\ntoken = abcdef1234567890abcdef\n\
         ## More\nmore plain text\n",
        false,
    );
    let (addr, handle) = serve(&temp.0).await;
    let mut client = client_at(addr);

    let text = tool_text(
        &mut client,
        "wiki_read",
        json!({"page": "wiki/documents/plain"}),
    );
    assert!(
        text.contains(
            "(Markdown, 3 passages)\nImported as written (--no-redact): private blocks and \
             credential-shaped strings are not redacted.\n\nContents:"
        ),
        "{text}"
    );
    assert!(
        text.contains("token = abcdef1234567890abcdef"),
        "as-written text is served unredacted: {text}"
    );

    let section = tool_text(
        &mut client,
        "wiki_read",
        json!({"page": "wiki/documents/plain", "section": "Detail"}),
    );
    assert!(
        section.contains(
            "(Markdown)\nImported as written (--no-redact): private blocks and \
             credential-shaped strings are not redacted.\n\n## Detail\n\
             token = abcdef1234567890abcdef"
        ),
        "{section}"
    );

    drop(client);
    handle.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_docs_search_returns_a_document_page() {
    let temp = seeded_store("mcp-wiki-search-isolation");
    import_source(
        &temp.0,
        "quokka.md",
        "# Quokka Care\nquokkafarming needs shade\n## Diet\nleaves and stems\n",
        true,
    );
    let (addr, handle) = serve(&temp.0).await;
    let mut client = client_at(addr);

    for scope in ["code", "memory"] {
        let text = tool_text(
            &mut client,
            "search",
            json!({"query": "quokkafarming", "scope": scope}),
        );
        assert!(
            !text.contains("wiki/documents/"),
            "scope {scope} named a document page: {text}"
        );
        assert!(
            !text.contains("Quokka Care"),
            "scope {scope} leaked the page title: {text}"
        );
        assert!(
            !text.contains("shade"),
            "scope {scope} leaked document text: {text}"
        );
    }

    let text = tool_text(
        &mut client,
        "search",
        json!({"query": "quokkafarming", "scope": "docs"}),
    );
    assert!(
        text.contains("page wiki/documents/quokka"),
        "positive control: {text}"
    );

    drop(client);
    handle.stop();
}

fn page_files(workspace: &std::path::Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    let root = workspace.join(".knowledge").join("wiki").join("documents");
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("documents dir") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let rel = path
                    .strip_prefix(workspace)
                    .expect("under the workspace")
                    .to_string_lossy()
                    .into_owned();
                files.insert(rel, std::fs::read(&path).expect("read page file"));
            }
        }
    }
    files
}

fn vector_rows(workspace: &std::path::Path) -> Vec<String> {
    let conn = rusqlite::Connection::open(workspace.join("nav-store.kg")).expect("open store");
    let mut stmt = conn
        .prepare(
            "SELECT doc_id, passage_index, model, dim, hex(vec), split_ver, embedded_at \
             FROM document_embeddings ORDER BY doc_id, passage_index, model",
        )
        .expect("prepare vector query");
    let rows = stmt
        .query_map([], |row| {
            Ok(format!(
                "{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, Option<String>>(6)?,
            ))
        })
        .expect("vector query");
    rows.map(|row| row.expect("row")).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn mcp_calls_never_change_a_document_page() {
    let temp = seeded_store("mcp-wiki-docs-read-only");
    import_source(
        &temp.0,
        "notes.md",
        "# Field Notes\noverview sentence\n## Storage\nstorage keeps the unit dry\n",
        true,
    );
    let pages_before = page_files(&temp.0);
    let vectors_before = vector_rows(&temp.0);
    assert!(!pages_before.is_empty(), "the document page is seeded");
    assert!(!vectors_before.is_empty(), "passage vectors are seeded");

    let (addr, handle) = serve(&temp.0).await;
    let mut client = client_at(addr);
    for args in [
        json!({"query": "storage", "scope": "docs"}),
        json!({"query": "zzz-no-match", "scope": "docs"}),
        json!({"query": "storage", "scope": "docs", "limit": 2}),
        json!({"query": "storage"}),
        json!({"query": "storage", "scope": "memory"}),
    ] {
        let _ = tool_text(&mut client, "search", args);
    }
    let _ = tool_text(
        &mut client,
        "wiki_read",
        json!({"page": "wiki/documents/notes"}),
    );
    let _ = tool_text(
        &mut client,
        "wiki_read",
        json!({"page": "wiki/documents/notes", "section": "Storage"}),
    );
    let _ = tool_text(
        &mut client,
        "wiki_read",
        json!({"page": "wiki/documents/ghost"}),
    );
    drop(client);
    handle.stop();

    assert_eq!(
        page_files(&temp.0),
        pages_before,
        "document pages are byte-identical after the calls"
    );
    assert_eq!(
        vector_rows(&temp.0),
        vectors_before,
        "passage vectors are unchanged after the calls"
    );
}
