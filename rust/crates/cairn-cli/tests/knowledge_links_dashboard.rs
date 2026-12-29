//! What the dashboard draws and lists from the stored links.

mod common;
#[path = "../../cairn-daemon/tests/common/mod.rs"]
mod mcp;

use std::io::{BufRead, BufReader};
use std::net::SocketAddr;
use std::path::Path;
use std::process::{Child, ChildStdout, Stdio};

use common::{DocFixture, cairn_command, run_cairn};
use regex::Regex;
use serde_json::Value;

struct Dashboard {
    process: Child,
    address: SocketAddr,
    _banner: BufReader<ChildStdout>,
}

impl Dashboard {
    fn start(fx: &DocFixture) -> Dashboard {
        let args = ["dashboard", "--db", &fx.db, "--port", "0"];
        let mut command = cairn_command(&fx.home, Some(&fx.ws), &env(fx), &args);
        command.stdout(Stdio::piped()).stderr(Stdio::null());
        let mut process = command.spawn().expect("start the dashboard");
        let mut banner = BufReader::new(process.stdout.take().expect("stdout"));
        let mut line = String::new();
        banner.read_line(&mut line).expect("banner");
        let address = line
            .split_once("http://")
            .and_then(|(_, rest)| rest.split_whitespace().next())
            .and_then(|address| address.parse().ok());
        // Built before the check, so that a bad banner still stops the process.
        let mut dashboard = Dashboard {
            process,
            address: SocketAddr::from(([127, 0, 0, 1], 0)),
            _banner: banner,
        };
        dashboard.address = address.unwrap_or_else(|| panic!("no address in {line:?}"));
        dashboard
    }

    fn page(&self, path: &str) -> String {
        let response =
            mcp::http_request(self.address, "GET", path, &[], None).expect("dashboard page");
        assert_eq!(response.status(), 200, "{path}: {}", response.body);
        response.body
    }
}

impl Drop for Dashboard {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn env(fx: &DocFixture) -> [(&'static str, &str); 2] {
    [("CAIRN_KNOWLEDGE", fx.knowledge.as_str()), ("TZ", "UTC")]
}

fn stdout(fx: &DocFixture, args: &[&str]) {
    let run = run_cairn(&fx.home, Some(&fx.ws), &env(fx), args, None);
    assert!(run.ok(), "{args:?}: {}", run.report());
}

fn copy_tree(from: &Path, to: &Path, dir: &str) {
    std::fs::create_dir_all(to).expect("folder");
    for item in std::fs::read_dir(from).expect("fixture folder") {
        let item = item.expect("fixture item");
        let target = to.join(item.file_name());
        if item.path().is_dir() {
            copy_tree(&item.path(), &target, dir);
            continue;
        }
        let bytes = std::fs::read(item.path()).expect("fixture file");
        let bytes = match String::from_utf8(bytes) {
            Ok(text) => text.replace("<DIR>", dir).into_bytes(),
            Err(binary) => binary.into_bytes(),
        };
        std::fs::write(target, bytes).expect("copy");
    }
}

/// An empty workspace laid out as the recorded one, with the project and the documents.
fn workspace(tag: &str, fixture: &Path) -> DocFixture {
    let mut fx = DocFixture::new(tag);
    let dir = fx.ws.to_str().expect("utf8").to_string();
    fx.db = format!("{dir}/index.kg");
    fx.knowledge = format!("{dir}/.knowledge");
    copy_tree(&fixture.join("project"), &fx.ws.join("repo"), &dir);
    std::fs::create_dir_all(fx.ws.join("repo/.git")).expect("repository marker");
    copy_tree(&fixture.join("docs"), &fx.docs, &dir);
    fx
}

fn main_element(page: &str) -> &str {
    let open = page.find("<main").expect("main element");
    let start = page[..open].rfind('\n').map_or(0, |at| at + 1);
    let close = open + page[open..].find("</main>").expect("end of main");
    let end = page[close..]
        .find('\n')
        .map_or(page.len(), |at| close + at + 1);
    &page[start..end]
}

/// The graph data and the page around it.
fn graph_of(page: &str) -> (Value, String) {
    let open = r#"<script id="knowledge-graph-data" type="application/json">"#;
    let (above, rest) = page.split_once(open).expect("graph data");
    let (data, below) = rest.split_once("</script>").expect("end of the data");
    let data = serde_json::from_str(data).expect("graph json");
    (data, format!("{above}{open}</script>{below}"))
}

/// The part of a document page under the heading `id`.
fn section<'a>(page: &'a str, id: &str) -> &'a str {
    let marker = format!(r#"aria-labelledby="{id}""#);
    let (_, rest) = page.split_once(&marker).expect("section");
    rest.split_once("</section>").expect("end of section").0
}

fn captures(text: &str, pattern: &str) -> Vec<String> {
    let pattern = Regex::new(pattern).expect("pattern");
    pattern
        .captures_iter(text)
        .map(|found| found[1].replace("&#x2f;", "/"))
        .collect()
}

fn related(page: &str) -> Vec<String> {
    let mut ids = captures(
        section(page, "rel-heading"),
        r#"href="&#x2f;(knowledge[^"]*)""#,
    );
    ids.sort();
    ids
}

fn linked_code(page: &str) -> Vec<String> {
    captures(section(page, "refs-heading"), "<code>([^<]*)</code>")
}

fn reworded(recorded: &str) -> String {
    recorded
        .replace("other documents.", "other knowledge documents.")
        .replace(
            ", supersede markers, and shared tags or modules index as relationships on the next rebuild",
            " and supersede markers that name one show up here",
        )
        .replace("extracted and derived links", "extracted links")
}

#[test]
fn dashboard_draws_the_new_links_only() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/knowledge-graph");
    let recorded =
        std::fs::read_to_string(fixture.join("answers/dashboard.json")).expect("answers");
    let recorded: Value = serde_json::from_str(&recorded).expect("recorded json");
    let recorded_main = |project: &str, path: &str| {
        recorded[project]["pages"]
            .as_array()
            .expect("pages")
            .iter()
            .find(|page| page["path"] == path)
            .and_then(|page| page["main"].as_str())
            .unwrap_or_else(|| panic!("{path} is not recorded"))
            .to_string()
    };

    let fx = workspace("dashboard-linked", &fixture);
    copy_tree(&fixture.join("bundle"), &fx.knowledge_path(), "<DIR>");
    std::fs::copy(fixture.join("baseline.kg"), &fx.db).expect("store");
    stdout(&fx, &["knowledge", "rebuild", "--db", &fx.db]);
    let dashboard = Dashboard::start(&fx);

    let (graph, around) = graph_of(main_element(&dashboard.page("/knowledge/graph")));
    let drawn: Vec<String> = graph["edges"]
        .as_array()
        .expect("edges")
        .iter()
        .map(|edge| {
            let field = |key: &str| edge[key].as_str().expect("edge field");
            format!(
                "{} {} {}",
                field("source"),
                field("relation"),
                field("target")
            )
        })
        .collect();
    let window = "knowledge/spec/cancel-window";
    let first_window = "knowledge/spec/cancel-window-v1";
    let policy = "knowledge/spec/refund-policy";
    let stock = "knowledge/business-rule/stock-first";
    let adr = "knowledge/decision/workspace-adr";
    let keep = format!("{adr}-0001-keep-parcels-md-keep-parcels-for-a-week");
    let give_back = format!("{adr}-0002-return-parcels-md-return-parcels-after-th");
    let one_step = "memory/tribal/cancel-in-one-step-77aa10";
    let two_steps = "memory/tribal/cancel-in-two-steps-c4d5e6";
    let old_rules = "memory/archived/old-cancel-rules-77ab01";
    assert_eq!(
        drawn,
        [
            format!("{stock} references {policy}"),
            format!("{keep} superseded-by {give_back}"),
            format!("{give_back} supersedes {keep}"),
            format!("{window} supersedes {first_window}"),
            format!("{window} relates-to {policy}"),
            format!("{policy} relates-to {window}"),
            format!("{old_rules} references {first_window}"),
            format!("{one_step} superseded-by {two_steps}"),
            format!("{two_steps} supersedes {one_step}"),
        ]
    );
    let (_, recorded_around) = graph_of(&recorded_main("with_links", "/knowledge/graph"));
    assert_eq!(
        around,
        reworded(&recorded_around).replace("14 edges shown", "9 edges shown")
    );

    let page = dashboard.page(&format!("/{policy}"));
    assert_eq!(related(&page), [stock, window]);
    assert_eq!(linked_code(&page), ["refund_card"]);
    let place = section(&page, "refs-heading").replace("&#x2f;", "/");
    assert!(place.contains("repo/shop/payments.py:4"), "{place}");

    // The memory that names this document has no page of its own to link to.
    let page = dashboard.page(&format!("/{first_window}"));
    assert_eq!(related(&page), [window]);

    let page = dashboard.page("/knowledge/workflow/cancel-an-order");
    assert_eq!(related(&page), [""; 0]);
    assert!(
        page.contains("no stored links to other knowledge documents."),
        "{page}"
    );
    assert_eq!(
        linked_code(&page),
        [
            "OrderBook.cancel_order",
            "refund_card",
            "release_stock",
            "repo/shop/payments.py",
            "repo/shop/stock.py",
        ]
    );
    drop(dashboard);

    let fx = workspace("dashboard-unlinked", &fixture);
    let dir = fx.ws.to_str().expect("utf8");
    stdout(&fx, &["index", "--workspace", dir, "--db", &fx.db]);
    let typed = format!("{dir}/docs/typed");
    stdout(
        &fx,
        &[
            "knowledge",
            "import",
            &typed,
            "--type",
            "spec",
            "--db",
            &fx.db,
        ],
    );
    let dashboard = Dashboard::start(&fx);
    let times = Regex::new(r"\d{4}-\d\d-\d\d(T[\d:.]+(Z|\+00:00)?| \d\d:\d\d(:\d\d)?( UTC)?)")
        .expect("pattern");
    for path in [
        "/knowledge",
        "/knowledge/graph",
        "/knowledge/spec/packing-typed",
        "/knowledge/graph/inspect?doc=knowledge/spec/packing-typed",
    ] {
        let body = dashboard.page(path);
        // The inspect panel is a fragment without a main element.
        let shown = if body.contains("<main") {
            main_element(&body)
        } else {
            &body
        };
        let expected = reworded(&recorded_main("without_links", path));
        assert_eq!(times.replace_all(shown, "<TIME>"), expected, "{path}");
    }
    let (graph, _) = graph_of(&dashboard.page("/knowledge/graph"));
    assert_eq!(graph, recorded["without_links"]["graph"]);
}
