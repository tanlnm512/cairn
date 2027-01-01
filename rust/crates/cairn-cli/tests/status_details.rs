//! `status --details` shows every number of the store.

mod common;

use cairn_build::scip::proto;
use prost::Message as _;

use common::{DocFixture, Run};

const UTIL: &str = "def add(a, b):\n    return a + b\n";
const APP: &str = "from pkg.util import add\n\n\ndef main():\n    return add(1, 2)\n";
const STORE: &str = "import os\n\n\nclass Disk:\n    def save(self):\n        return os.getcwd()\n\n\n\
                     class Memory:\n    def save(self):\n        return None\n\n\n\
                     def flush(target):\n    target.save()\n    missing()\n";
const VIEW: &str = "export function render(): string {\n  return label();\n}\n\n\
                    function label(): string {\n  return \"x\";\n}\n";

fn occurrence(symbol: &str, roles: i32, line: i32, start: i32, end: i32) -> proto::Occurrence {
    proto::Occurrence {
        symbol: format!("scip-python python fixture 1.0.0 {symbol}"),
        symbol_roles: roles,
        typed_range: Some(proto::occurrence::TypedRange::SingleLineRange(
            proto::SingleLineRange {
                line,
                start_character: start,
                end_character: end,
            },
        )),
        ..proto::Occurrence::default()
    }
}

fn compiler_index() -> Vec<u8> {
    let definition = 1;
    let document = |path: &str, occurrences| proto::Document {
        relative_path: path.to_string(),
        occurrences,
        ..proto::Document::default()
    };
    proto::Index {
        documents: vec![
            document(
                "pkg/util.py",
                vec![occurrence("util/add().", definition, 0, 4, 7)],
            ),
            document(
                "pkg/app.py",
                vec![
                    occurrence("app/main().", definition, 3, 4, 8),
                    occurrence("util/add().", 0, 4, 11, 14),
                ],
            ),
        ],
        ..proto::Index::default()
    }
    .encode_to_vec()
}

fn run(fx: &DocFixture, args: &[&str]) -> Run {
    let env = [
        ("CAIRN_DB", fx.db.as_str()),
        ("CAIRN_KNOWLEDGE", fx.knowledge.as_str()),
    ];
    fx.run(&env, args)
}

fn done(fx: &DocFixture, args: &[&str]) -> String {
    let out = run(fx, args);
    assert!(out.ok(), "{args:?}: {}", out.report());
    out.stdout
}

fn index(fx: &DocFixture) {
    let ws = fx.ws.to_str().expect("utf8 workspace");
    done(fx, &["index", "--workspace", ws]);
}

fn two_repositories() -> DocFixture {
    let fx = DocFixture::new("status-details");
    fx.write_ws("alpha/.git/HEAD", b"ref: refs/heads/main\n");
    fx.write_ws("alpha/pkg/util.py", UTIL.as_bytes());
    fx.write_ws("alpha/pkg/app.py", APP.as_bytes());
    fx.write_ws("alpha/pkg/table.py", "#".repeat(1_000_001).as_bytes());
    fx.write_ws("alpha/bundle.min.js", b"x");
    fx.write_ws("beta/.git/HEAD", b"ref: refs/heads/main\n");
    fx.write_ws("beta/store.py", STORE.as_bytes());
    fx.write_ws("beta/view.ts", VIEW.as_bytes());
    index(&fx);
    let scip = fx.write_ws("alpha.scip", &compiler_index());
    let ws = fx.ws.to_str().expect("utf8 workspace");
    let scip = scip.to_str().expect("utf8 index");
    done(&fx, &["import-scip", scip, "--workspace", ws]);

    let guide = fx.write("guide.md", b"# Guide\n\nHow the store is kept.\n");
    done(
        &fx,
        &["knowledge", "import", guide.to_str().expect("utf8 guide")],
    );
    done(&fx, &["memory", "record", "decision", "Keep one store"]);
    done(
        &fx,
        &["memory", "record", "pattern", "Flush before reading"],
    );
    rusqlite::Connection::open(&fx.db)
        .expect("open store")
        .execute(
            "INSERT INTO parse_errors (id, file_path, repo_id, error_message, timestamp) \
             VALUES ('e1', 'broken.py', 'beta', 'unreadable', 1.0)",
            [],
        )
        .expect("parse error");
    fx
}

/// What 0.29.0 `stats` printed for `two_repositories`, split at the rows `status` shares.
const GRAPH_ROWS: &str = "\
graph        2 repos · 13 symbols · 15 edges
files        4
imports      2
resolution   2 exact / 1 ambiguous / 2 unresolved (67% / 33% of resolved)
documents    1 page
";

/// The same values, their column moved by the longest label of the detail rows.
const GRAPH_ROWS_IN_DETAILS: &str = "\
graph          2 repos · 13 symbols · 15 edges
files          4
imports        2
resolution     2 exact / 1 ambiguous / 2 unresolved (67% / 33% of resolved)
documents      1 page
";

const DETAIL_ROWS: &str = "\
edges          15 (12 resolved)
edge sources   14 tree-sitter / 1 scip
exact share    python 50%  typescript 100%
skipped        2 (not indexed)

By repo
  repo   count
  beta       9
  alpha      4

By kind
  kind      count
  function      5
  module        4
  class         2
  method        2

Skipped by reason
  reason          count
  minified_asset      1
  size_cap            1
";

#[test]
fn status_details_shows_every_number_of_stats() {
    let fx = two_repositories();
    let plain = done(&fx, &["status"]);
    let details = done(&fx, &["status", "--details"]);
    assert_eq!(done(&fx, &["status", "--details", "--db", &fx.db]), details);

    let tiers = |out: &str| -> Vec<Vec<String>> {
        out.lines()
            .skip(GRAPH_ROWS.lines().count())
            .take_while(|line| line.starts_with("  "))
            .map(|line| line.split_whitespace().map(str::to_string).collect())
            .collect()
    };
    assert!(plain.starts_with(GRAPH_ROWS), "{plain}");
    assert!(details.starts_with(GRAPH_ROWS_IN_DETAILS), "{details}");
    assert_eq!(tiers(&plain).len(), 5, "{plain}");
    assert_eq!(tiers(&details), tiers(&plain), "{details}");
    let errors = &plain[plain.find("! Parse errors: 1").expect("parse errors")..];
    assert_eq!(errors, "! Parse errors: 1\n  broken.py — unreadable\n");
    assert!(
        details.ends_with(&format!("{DETAIL_ROWS}{errors}")),
        "{details}"
    );

    let small = DocFixture::new("status-details-plain");
    small.write_ws("solo/.git/HEAD", b"ref: refs/heads/main\n");
    small.write_ws("solo/one.py", b"def one():\n    return 1\n");
    index(&small);
    let out = done(&small, &["status", "--details"]);
    assert!(out.starts_with("graph        1 repo · "), "{out}");
    assert!(
        out.contains("\nedges        ") && out.contains("\nBy kind\n"),
        "{out}"
    );
    for absent in [
        "edge sources",
        "exact share",
        "skipped",
        "Skipped by reason",
    ] {
        assert!(!out.contains(absent), "{absent}: {out}");
    }

    let missing = fx.ws.join("missing.kg");
    let missing = missing.to_str().expect("utf8 path");
    let plain = run(&fx, &["status", "--db", missing]);
    let details = run(&fx, &["status", "--details", "--db", missing]);
    assert_eq!(plain.code, Some(1), "{}", plain.report());
    assert!(
        plain.stderr.contains("store not found at") && plain.stderr.contains("cairn index"),
        "{}",
        plain.report()
    );
    assert_eq!(
        (details.code, details.stderr),
        (plain.code, plain.stderr),
        "{}",
        details.stdout
    );
}
