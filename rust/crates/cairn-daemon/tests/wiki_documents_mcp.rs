// F8
//! MCP document tools: wiki_search and wiki_read answer over the wire, the
//! catalog gains exactly those two read-only tools, and no call changes a page.

use std::collections::BTreeMap;
use std::net::SocketAddr;

use cairn_daemon::server::{self, DaemonConfig};
use cairn_query::tools_documents::import::{ImportRequest, import_documents};
use common::{McpClient, seeded_store};
use serde_json::{Value, json};

mod common;

/// Temporary env override; the fixture's held ENV_LOCK serializes every write.
struct EnvOverride {
    saved: Vec<(&'static str, Option<String>)>,
}

impl EnvOverride {
    fn new(overrides: &[(&'static str, &str)]) -> Self {
        let mut saved = Vec::new();
        for (key, value) in overrides {
            saved.push((*key, std::env::var(key).ok()));
            // SAFETY: the fixture's EnvPin holds ENV_LOCK for the test's lifetime.
            unsafe { std::env::set_var(key, value) };
        }
        Self { saved }
    }
}

impl Drop for EnvOverride {
    fn drop(&mut self) {
        for (key, value) in &self.saved {
            // SAFETY: ENV_LOCK is still held by the fixture.
            unsafe {
                match value {
                    Some(restored) => std::env::set_var(key, restored),
                    None => std::env::remove_var(key),
                }
            }
        }
    }
}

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
fn mcp_catalog_gains_exactly_wiki_search_and_wiki_read_as_read_only() {
    let catalog = cairn_daemon::tools::catalog();
    assert_eq!(catalog.len(), 26, "the catalog grows from 24 to 26 tools");
    let names: Vec<&str> = catalog.iter().map(|tool| tool.name.as_ref()).collect();
    assert_eq!(&names[24..], &["wiki_search", "wiki_read"]);

    let tool_of = |name: &str| {
        catalog
            .iter()
            .find(|tool| tool.name.as_ref() == name)
            .unwrap_or_else(|| panic!("{name} cataloged"))
    };
    let search = tool_of("wiki_search");
    assert_eq!(
        search.description.as_deref(),
        Some(
            "Search imported document pages for passages, by meaning and by keyword. \
              Each result names the page id and heading path to read with wiki_read."
        )
    );
    let read = tool_of("wiki_read");
    assert_eq!(
        read.description.as_deref(),
        Some(
            "Read an imported document page: its table of contents and text, or the text \
              of one section named by its heading path, as wiki_search prints it."
        )
    );
    for (tool, required) in [(search, &["query"][..]), (read, &["page"][..])] {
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
    let search_props = search.input_schema.get("properties").expect("properties");
    assert_eq!(search_props["query"]["type"], "string");
    assert_eq!(search_props["limit"]["default"], json!(10));
    assert_eq!(search_props["threshold"]["default"], json!(0.3));
    let read_props = read.input_schema.get("properties").expect("properties");
    assert_eq!(read_props["page"]["type"], "string");
    assert_eq!(read_props["section"]["type"], "string");
    assert!(
        read_props["section"].get("default").is_none(),
        "section stays optional without a default: {read_props}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn wiki_search_returns_ten_passages_by_default_at_a_zero_point_three_threshold() {
    let temp = seeded_store("mcp-wiki-search-defaults");
    let mut body = String::from("# Widget Notes\ngadget index of the manual\n");
    for section in 1..=12 {
        body.push_str(&format!(
            "## Section {section}\ngadget fact number {section}\n"
        ));
    }
    import_source(&temp.0, "widgets.md", &body, true);
    let (addr, handle) = serve(&temp.0).await;
    let mut client = client_at(addr);

    let text = tool_text(&mut client, "wiki_search", json!({"query": "gadget"}));
    assert!(
        text.starts_with("10 document passages matching 'gadget':\n"),
        "the default limit cuts at ten: {text}"
    );
    assert_eq!(
        text.matches("\n   page: wiki/documents/widgets").count(),
        10,
        "ten numbered passages: {text}"
    );
    assert!(
        !text.contains("Note:"),
        "a fully embedded corpus adds no note: {text}"
    );

    drop(client);
    handle.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn wiki_search_says_when_nothing_is_imported() {
    let temp = seeded_store("mcp-wiki-search-empty");
    let (addr, handle) = serve(&temp.0).await;
    let mut client = client_at(addr);

    let text = tool_text(&mut client, "wiki_search", json!({"query": "anything"}));
    assert_eq!(
        text,
        "No document pages are imported in this workspace. \
         Documents are imported from the terminal: cairn wiki import PATH"
    );

    drop(client);
    handle.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn wiki_search_says_when_matches_are_keyword_only_or_the_store_cannot_be_read() {
    let body = "# Field Notes\noverview sentence\n## Calibration\ncalibration needs a \
                steady hand\n## Storage\nstorage keeps the unit dry\n";

    // A passage without a vector matches by keyword only, and the answer says so.
    let temp = seeded_store("mcp-wiki-search-keyword");
    import_source(&temp.0, "notes.md", body, true);
    {
        let conn = rusqlite::Connection::open(temp.0.join("nav-store.kg")).expect("open store");
        conn.execute(
            "DELETE FROM document_embeddings \
             WHERE doc_id = 'wiki/documents/notes' AND passage_index = 2",
            [],
        )
        .expect("drop one vector");
    }
    let (addr, handle) = serve(&temp.0).await;
    let mut client = client_at(addr);
    let text = tool_text(&mut client, "wiki_search", json!({"query": "storage"}));
    assert!(text.contains("match: lexical"), "{text}");
    assert!(
        text.contains(
            "Note: 1 of 3 passages are not embedded and match by keyword only. \
             Importing the documents again from the terminal with an embedding backend \
             available enables search by meaning."
        ),
        "{text}"
    );
    drop(client);
    handle.stop();
    drop(temp);

    // No embedding backend: the unavailable note replaces the awaiting count.
    let temp = seeded_store("mcp-wiki-search-nobackend");
    import_source(&temp.0, "notes.md", body, true);
    let _unavailable = EnvOverride::new(&[
        ("CAIRN_EMBED_BACKEND", "server"),
        ("CAIRN_EMBED_BASE_URL", "not-a-url"),
    ]);
    let (addr, handle) = serve(&temp.0).await;
    let mut client = client_at(addr);
    let text = tool_text(&mut client, "wiki_search", json!({"query": "storage"}));
    assert!(text.contains("match: lexical"), "{text}");
    assert!(
        text.contains(
            "Note: the embedding backend is unavailable; these are keyword matches only."
        ),
        "{text}"
    );
    assert!(!text.contains("not embedded"), "{text}");
    drop(client);
    handle.stop();
    drop(_unavailable);
    drop(temp);

    // A missing store returns no passages and the missing-store note.
    let temp = seeded_store("mcp-wiki-search-nostore");
    import_source(&temp.0, "notes.md", body, true);
    std::fs::remove_file(temp.0.join("nav-store.kg")).expect("remove the store file");
    let (addr, handle) = serve(&temp.0).await;
    let mut client = client_at(addr);
    let text = tool_text(&mut client, "wiki_search", json!({"query": "storage"}));
    assert_eq!(
        text,
        "Note: document search is unavailable: this workspace has no store database yet."
    );
    drop(client);
    handle.stop();
    drop(temp);

    // An existing store that cannot be opened is reported with its reason.
    #[cfg(unix)]
    {
        let temp = seeded_store("mcp-wiki-search-unreadable");
        import_source(&temp.0, "notes.md", body, true);
        // A unix socket stand-in fails the read-only open; the short path
        // keeps the socket address under SUN_LEN.
        let store = std::env::temp_dir().join(format!(
            "cairn-mcp-store-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let listener =
            std::os::unix::net::UnixListener::bind(&store).expect("socket stands in for the store");
        let mut config = DaemonConfig::for_store(store.clone());
        config.api_key = None;
        config.workspace = temp.0.clone();
        config.knowledge_path = temp.0.join(".knowledge");
        let bind: SocketAddr = "127.0.0.1:0".parse().expect("bind addr");
        let (addr, handle) = server::serve_config(config, bind).await.expect("serve");
        let mut client = client_at(addr);
        let text = tool_text(&mut client, "wiki_search", json!({"query": "storage"}));
        assert!(
            text.starts_with(
                "Note: document search is unavailable: the store database could not be read ("
            ),
            "{text}"
        );
        drop(client);
        handle.stop();
        drop(listener);
        std::fs::remove_file(&store).expect("remove the socket stand-in");
        drop(temp);
    }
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
         Use wiki_search to find document pages."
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
async fn existing_mcp_tools_return_no_document_page() {
    let temp = seeded_store("mcp-wiki-search-isolation");
    import_source(
        &temp.0,
        "quokka.md",
        "# Quokka Care\nquokkafarming needs shade\n## Diet\nleaves and stems\n",
        true,
    );
    let (addr, handle) = serve(&temp.0).await;
    let mut client = client_at(addr);

    for tool in ["search_knowledge", "recall_memory"] {
        let text = tool_text(&mut client, tool, json!({"query": "quokkafarming"}));
        assert!(
            !text.contains("wiki/documents/"),
            "{tool} named a document page: {text}"
        );
        assert!(
            !text.contains("Quokka Care"),
            "{tool} leaked the page title: {text}"
        );
        assert!(
            !text.contains("shade"),
            "{tool} leaked document text: {text}"
        );
    }

    let text = tool_text(
        &mut client,
        "wiki_search",
        json!({"query": "quokkafarming"}),
    );
    assert!(
        text.contains("page: wiki/documents/quokka"),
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
    let _ = tool_text(&mut client, "wiki_search", json!({"query": "storage"}));
    let _ = tool_text(&mut client, "wiki_search", json!({"query": "zzz-no-match"}));
    let _ = tool_text(
        &mut client,
        "wiki_search",
        json!({"query": "storage", "limit": 2}),
    );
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
    let _ = tool_text(&mut client, "search_knowledge", json!({"query": "storage"}));
    let _ = tool_text(&mut client, "recall_memory", json!({"query": "storage"}));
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
