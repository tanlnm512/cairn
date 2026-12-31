//! The dashboard and editor answers, served by `cairn dashboard` in its own process.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, ChildStdout, Stdio};

use serde_json::Value;

mod common;

struct Dashboard {
    child: Child,
    address: String,
    _stdout: BufReader<ChildStdout>,
}

impl Dashboard {
    fn spawn(store: &common::DocFixture) -> Dashboard {
        let env = [("CAIRN_KNOWLEDGE", store.knowledge.as_str())];
        let args = ["dashboard", "--db", &store.db, "--port", "0"];
        let mut child = common::cairn_command(&store.home, Some(&store.home), &env, &args)
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn dashboard");
        let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
        let mut banner = String::new();
        stdout.read_line(&mut banner).expect("banner");
        let address = banner
            .split_once("http://")
            .and_then(|(_, rest)| rest.split_whitespace().next())
            .unwrap_or_else(|| panic!("no address in {banner:?}"))
            .to_string();
        Dashboard {
            child,
            address,
            _stdout: stdout,
        }
    }

    fn get(&self, path: &str) -> (String, String) {
        let mut stream = TcpStream::connect(&self.address).expect("connect");
        write!(
            stream,
            "GET {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            self.address
        )
        .expect("send");
        let mut response = String::new();
        stream.read_to_string(&mut response).expect("response");
        let (head, body) = response.split_once("\r\n\r\n").expect("body");
        let status = head.split_whitespace().nth(1).expect("status").to_string();
        // The templates escape `/` in attributes.
        (status, body.replace("&#x2f;", "/"))
    }

    fn page(&self, path: &str) -> String {
        let (status, body) = self.get(path);
        assert_eq!(status, "200", "{path}: {body}");
        body
    }

    fn json(&self, path: &str) -> Value {
        let body = self.page(path);
        serde_json::from_str(&body).unwrap_or_else(|err| panic!("{path}: {err}: {body}"))
    }
}

impl Drop for Dashboard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("target dir");
    for entry in std::fs::read_dir(from).expect("source dir") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy");
        }
    }
}

#[test]
fn editor_file_answer_has_no_compass_key() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/removals");
    let store = common::DocFixture::new("dash-editor-file");
    copy_tree(&fixtures.join("bundle"), Path::new(&store.knowledge));
    std::fs::copy(fixtures.join("baseline.kg"), &store.db).expect("store");
    let recorded =
        std::fs::read_to_string(fixtures.join("answers/dashboard.json")).expect("answers");
    let recorded: Value = serde_json::from_str(&recorded).expect("json");
    let cases: Vec<&Value> = recorded
        .as_array()
        .expect("setups")
        .iter()
        .flat_map(|setup| setup["pages"].as_array().expect("pages"))
        .filter(|page| {
            let path = page["path"].as_str().expect("path");
            path.starts_with("/editor/file?")
        })
        .collect();
    // One file has a leftover guide and memories, the other has neither.
    assert_eq!(cases.len(), 2);

    let dashboard = Dashboard::spawn(&store);
    for case in cases {
        let path = case["path"].as_str().expect("path");
        let mut expected = case["json"].clone();
        expected
            .as_object_mut()
            .expect("object")
            .remove("compass")
            .expect("the recorded answer has the key");
        assert_eq!(dashboard.json(path), expected, "{path}");
    }
}

fn texts<'a>(html: &'a str, open: &str) -> Vec<&'a str> {
    html.split(open)
        .skip(1)
        .map(|rest| rest.split('<').next().unwrap_or_default().trim())
        .collect()
}

fn between<'a>(html: &'a str, start: &str, end: &str) -> &'a str {
    let rest = html
        .split_once(start)
        .unwrap_or_else(|| panic!("no {start}: {html}"))
        .1;
    rest.split_once(end)
        .unwrap_or_else(|| panic!("no {end}: {html}"))
        .0
}

fn visible_text(html: &str) -> String {
    let text: String = html
        .split('<')
        .map(|part| part.split_once('>').map_or(part, |(_, text)| text))
        .collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn dashboard_shows_documents_and_no_removed_page() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/removals");
    let store = common::DocFixture::new("dash-documents");
    copy_tree(&fixtures.join("bundle"), Path::new(&store.knowledge));
    std::fs::copy(fixtures.join("baseline.kg"), &store.db).expect("store");
    let knowledge = Path::new(&store.knowledge);
    std::fs::write(knowledge.join("_wiki/manifest.json"), "{not json").expect("manifest");
    assert!(knowledge.join("wiki/pages/repo/overview.md").is_file());
    assert!(knowledge.join("_tasks").is_dir());

    let dashboard = Dashboard::spawn(&store);

    let start = dashboard.page("/");
    let nav = between(&start, "<nav class=\"side-nav\">", "</nav>");
    assert_eq!(
        texts(nav, "<span>"),
        [
            "Workspaces",
            "Projects",
            "Graph",
            "Knowledge",
            "Documents",
            "Memory",
            "History",
            "Tokens",
            "Chains",
            "Health",
            "Embeddings",
            "Database",
            "Settings",
        ]
    );
    let groups = nav.split("<div class=\"nav-group").collect::<Vec<_>>();
    let knowledge_group = groups
        .iter()
        .find(|group| group.contains(">Knowledge</div>"))
        .expect("Knowledge group");
    assert_eq!(
        texts(knowledge_group, "<span>"),
        ["Knowledge", "Documents", "Memory"]
    );
    assert_eq!(
        texts(&start, "<span class=\"launcher-title\">"),
        [
            "Workspaces",
            "Projects &amp; index status",
            "Graph explorer",
            "Tool-call history",
            "Token usage",
            "Session chains",
            "Health",
            "Knowledge",
            "Memory",
            "Documents",
            "Embeddings",
            "Settings",
        ]
    );
    assert_eq!(
        texts(&start, "<span class=\"launcher-blurb\">")[9],
        "Imported documents"
    );

    let palette = dashboard.page("/palette/results");
    assert!(palette.contains("Documents"), "{palette}");
    for page in [&start, &palette] {
        for gone in ["Wiki", "Tasks", "Task queue", "/tasks"] {
            assert!(!page.contains(gone), "{gone}: {page}");
        }
    }

    let documents = dashboard.page("/wiki");
    for shown in [
        "<h1>Documents</h1>",
        "<div class=\"topbar-title\">Documents</div>",
        ">Your imported documents.</p>",
        "placeholder=\"Search documents by title or meaning\"",
        "<button type=\"submit\">Search</button>",
    ] {
        assert!(documents.contains(shown), "{shown}: {documents}");
    }
    let content = between(&documents, "<main", "</main>");
    let links: Vec<&str> = content
        .split("href=\"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .collect();
    assert_eq!(links, ["/documents/cancel-rules", "/documents/returns"]);
    for gone in ["Wiki", "State:", "manifest", "<h2"] {
        assert!(!content.contains(gone), "{gone}: {content}");
    }
    for old in ["/wiki?state=promoted", "/wiki?state=failed&repo=repo"] {
        assert_eq!(between(&dashboard.page(old), "<main", "</main>"), content);
    }

    let results = dashboard.page("/wiki?q=cancel");
    let content = between(&results, "<main", "</main>");
    assert!(content.contains("doc-passage-hit"), "{content}");
    assert!(!content.contains("wiki/pages/"), "{content}");
    assert!(!content.contains("Wiki"), "{content}");

    let document = dashboard.page("/documents/returns");
    let breadcrumb = between(&document, "aria-label=\"Breadcrumb\">", "</nav>");
    assert_eq!(visible_text(breadcrumb), "Documents / Returns");
    let (status, missing) = dashboard.get("/documents/nosuch");
    assert_eq!(status, "404", "{missing}");
    assert!(
        missing.contains("<a href=\"/wiki\">Back to the documents</a>"),
        "{missing}"
    );

    let unknown = dashboard.get("/nosuch");
    assert_eq!(unknown.0, "404");
    for removed in ["/tasks", "/wiki/repo/overview"] {
        assert_eq!(dashboard.get(removed), unknown, "{removed}");
    }

    let bare = common::DocFixture::new("dash-documents-empty");
    std::fs::create_dir_all(&bare.knowledge).expect("knowledge");
    std::fs::copy(fixtures.join("baseline.kg"), &bare.db).expect("store");
    let empty = Dashboard::spawn(&bare).page("/wiki");
    assert!(
        empty.contains(
            "No documents imported yet — import some with <code>cairn knowledge import PATH</code>."
        ),
        "{empty}"
    );
}
