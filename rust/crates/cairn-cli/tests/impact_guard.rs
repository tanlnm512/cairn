//! `cairn impact` shares the query layer's rows with `callers`, hides test symbols and caps rows
//! for very common names.

mod common;

use common::cairn;
use serde_json::Value;

fn parse_json(out: &str) -> Value {
    serde_json::from_str(out.trim()).expect("json output")
}

#[test]
fn callers_and_impact_share_the_query_layer_row_path() {
    let home = std::env::temp_dir().join(format!("cairn-impact-parity-{}", std::process::id()));
    let ws = home.join("ws");
    let repo = ws.join("repo");
    std::fs::create_dir_all(repo.join(".git")).expect("scratch repo");
    std::fs::write(
        repo.join("mod.py"),
        "class Gate:\n    def open(self):\n        return 1\n\n\ndef caller():\n    return Gate().open()\n",
    )
    .expect("fixture");
    let db = home.join("store.kg");
    let db = db.to_str().expect("utf8 path");
    let (built, out) = cairn(
        &home,
        None,
        None,
        &[
            "build",
            "--workspace",
            ws.to_str().expect("utf8"),
            "--db",
            db,
        ],
    );
    assert!(built, "{out}");

    // The qualified name resolves through the shared definition ladder: the
    // CLI exits 0 and returns the same rows as the bare name.
    let (bare_ok, bare) = cairn(
        &home,
        None,
        None,
        &["callers", "open", "--db", db, "--no-refresh", "--json"],
    );
    assert!(bare_ok, "{bare}");
    let (qualified_ok, qualified) = cairn(
        &home,
        None,
        None,
        &["callers", "Gate.open", "--db", db, "--no-refresh", "--json"],
    );
    assert!(qualified_ok, "qualified name must resolve: {qualified}");
    let strip = |v: Value| -> String {
        serde_json::to_string(&v.as_array().map(|rows| {
            rows.iter()
                .map(|r| r.get("caller_id").cloned().unwrap_or(Value::Null))
                .collect::<Vec<_>>()
        }))
        .unwrap_or_default()
    };
    assert_eq!(
        strip(parse_json(&qualified)),
        strip(parse_json(&bare)),
        "qualified callers must equal bare callers"
    );

    // The CLI impact carries the cross-repo section shape the MCP path renders.
    let (ok, out) = cairn(
        &home,
        None,
        None,
        &["impact", "open", "--db", db, "--no-refresh", "--json"],
    );
    assert!(ok, "{out}");
    let parsed = parse_json(&out);
    assert!(parsed.get("impacted").is_some(), "{out}");

    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn impact_hides_tests_and_caps_rows_for_common_names() {
    let home = std::env::temp_dir().join(format!("cairn-impact-common-{}", std::process::id()));
    let ws = home.join("ws");
    let repo = ws.join("repo");
    std::fs::create_dir_all(repo.join(".git")).expect("scratch repo");
    std::fs::create_dir_all(repo.join("tests")).expect("tests dir");
    let callers: String = (0..110)
        .map(|i| format!("def user_{i}():\n    common()\n\n\n"))
        .collect();
    std::fs::write(
        repo.join("mod.py"),
        format!("def common():\n    pass\n\n\n{callers}"),
    )
    .expect("fixture");
    std::fs::write(
        repo.join("tests/test_mod.py"),
        "from mod import common\n\n\ndef test_common():\n    common()\n",
    )
    .expect("test fixture");
    let db = home.join("store.kg");
    let db = db.to_str().expect("utf8 path");
    let (built, out) = cairn(
        &home,
        None,
        None,
        &[
            "build",
            "--workspace",
            ws.to_str().expect("utf8"),
            "--db",
            db,
        ],
    );
    assert!(built, "{out}");

    let impact = |extra: &[&str]| {
        let mut args = vec!["impact", "common", "--db", db, "--no-refresh"];
        args.extend_from_slice(extra);
        cairn(&home, None, None, &args)
    };

    let (ok, plain) = impact(&[]);
    assert!(ok, "{plain}");
    assert!(plain.contains("Total impacted: 110"), "{plain}");
    assert!(
        plain.contains("Tests excluded: 1 (--include-tests lists them)"),
        "{plain}"
    );
    assert!(
        plain.contains("... and 105 more"),
        "common names list few rows: {plain}"
    );
    assert!(!plain.contains("test_common"), "{plain}");

    let (ok, with_tests) = impact(&["--include-tests"]);
    assert!(ok, "{with_tests}");
    assert!(with_tests.contains("Total impacted: 111"), "{with_tests}");
    assert!(!with_tests.contains("Tests excluded"), "{with_tests}");

    let (_, as_json) = impact(&["--json"]);
    let as_json = parse_json(&as_json);
    assert_eq!(as_json["total"], 110);
    assert_eq!(as_json["tests_excluded"], 1);
    assert_eq!(
        as_json["impacted"].as_array().expect("rows").len(),
        110,
        "json keeps the full list"
    );

    let _ = std::fs::remove_dir_all(&home);
}
