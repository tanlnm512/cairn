//! `cairn impact` shares the query layer's rows with `callers`, hides test symbols and caps rows
//! for very common names.

mod common;

use common::{Fixture, Run, cairn, run_cairn};
use serde_json::Value;
use std::path::Path;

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
            "index",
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
            "index",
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

fn run_in(fx: &Fixture, cwd: &Path, args: &[&str]) -> Run {
    let no_env: &[(&str, &str)] = &[];
    run_cairn(&fx.home, Some(cwd), no_env, args, None)
}

/// `impact ARGS` over the fixture store, from its workspace.
fn impact_in(fx: &Fixture, args: &[&str]) -> Run {
    let mut all = vec!["impact", "--db", &fx.db];
    all.extend_from_slice(args);
    run_in(fx, &fx.ws, &all)
}

/// The call chain, indexed.
fn indexed_chain(tag: &str) -> Fixture {
    let fx = Fixture::new(tag);
    fx.commit_call_chain();
    let workspace = fx.ws.to_str().expect("utf8 ws");
    let run = run_in(
        &fx,
        &fx.ws,
        &["index", "--workspace", workspace, "--db", &fx.db],
    );
    assert!(run.ok(), "{}", run.report());
    fx
}

fn change_base(fx: &Fixture) {
    let path = fx.repo.join("mod.py");
    let source = std::fs::read_to_string(&path).expect("source");
    std::fs::write(&path, source.replace("return 1", "return 2")).expect("change");
}

#[test]
fn impact_diff_takes_the_options_of_blast_and_refuses_the_rest() {
    let changed = indexed_chain("impact-diff");
    change_base(&changed);
    let unchanged = indexed_chain("impact-diff-clean");
    let written = changed.home.join("written");
    let output = written.to_str().expect("utf8 output");

    let answered: [&[&str]; 10] = [
        &[],
        &["--base", "HEAD"],
        &["--format", "text"],
        &["--format", "markdown"],
        &["--format", "mermaid"],
        &["--format", "json"],
        &["--json"],
        &["--refresh"],
        &["--no-refresh"],
        &["--output", output],
    ];
    for options in answered {
        let args = [&["--diff"], options].concat();
        for fx in [&changed, &unchanged] {
            let run = impact_in(fx, &args);
            assert!(run.ok(), "{args:?}: {}", run.report());
        }
    }
    assert!(written.is_file(), "--output writes the file");
    let coloured = impact_in(
        &changed,
        &["--diff", "--color", "always", "--output", output],
    );
    assert!(coloured.ok(), "{}", coloured.report());
    let report = std::fs::read_to_string(&written).expect("report");
    assert!(report.starts_with("Blast radius\n"), "{report:?}");
    assert!(!report.contains('\x1b'), "{report:?}");
    let shown = impact_in(&changed, &["--diff", "--color", "always"]);
    for heading in ["\x1b[1mBlast radius\x1b[0m\n", "\x1b[1mArea: "] {
        assert!(shown.stdout.contains(heading), "{}", shown.report());
    }
    std::fs::remove_file(&written).expect("remove output");

    let as_format = impact_in(&changed, &["--diff", "--format", "json", "--no-refresh"]);
    let as_flag = impact_in(&changed, &["--diff", "--json", "--no-refresh"]);
    assert!(as_format.stdout.contains("mid"), "{}", as_format.report());
    assert_eq!(as_flag.stdout, as_format.stdout);

    let refused: [&[&str]; 11] = [
        &["--diff", "--json", "--format", "json"],
        &["--diff", "base"],
        &["--diff", "--depth", "10"],
        &["--diff", "--strict"],
        &["--diff", "--include-tests"],
        &["--base", "HEAD"],
        &["--format", "json"],
        &[],
        &["base", "--base", "HEAD"],
        &["base", "--format", "json"],
        &["--depth", "2", "--base", "HEAD"],
    ];
    for options in refused {
        // Also asked for a file, so that a run that goes on would write it.
        let asking = [options, &["--output", output]].concat();
        for args in [options, &asking] {
            let run = impact_in(&changed, args);
            assert_eq!(run.code, Some(2), "{args:?}: {}", run.report());
            assert!(run.stdout.is_empty(), "{args:?}: {}", run.report());
            assert!(!written.exists(), "{args:?} wrote a file");
        }
    }

    let unknown_base = impact_in(&changed, &["--diff", "--base", "no-such-ref"]);
    assert_eq!(unknown_base.code, Some(1), "{}", unknown_base.report());

    let missing = changed.home.join("no-store.kg");
    let no_store = run_in(
        &changed,
        &changed.ws,
        &[
            "impact",
            "--diff",
            "--db",
            missing.to_str().expect("utf8 db"),
        ],
    );
    assert_eq!(no_store.code, Some(1), "{}", no_store.report());
    assert!(!missing.exists(), "a read creates no store");

    std::fs::rename(unchanged.repo.join(".git"), unchanged.home.join("git-dir"))
        .expect("move the git directory away");
    let with_base: [&[&str]; 2] = [&["--diff"], &["--diff", "--base", "main"]];
    for args in with_base {
        let run = impact_in(&unchanged, args);
        assert_eq!(run.code, Some(1), "{args:?}: {}", run.report());
        assert!(
            run.stderr.contains("re-index with 'cairn sync'"),
            "{}",
            run.report()
        );
    }
}

#[test]
fn impact_without_symbol_or_diff_says_which_to_use() {
    let fx = indexed_chain("impact-no-target");
    let line = "error: 'cairn impact' needs a SYMBOL or --diff: 'cairn impact SYMBOL' shows what \
                breaks if it changes, 'cairn impact --diff' what your git changes reach.";
    let without_target: [&[&str]; 3] = [&[], &["--json"], &["--depth", "2"]];
    for args in without_target {
        let run = impact_in(&fx, args);
        assert_eq!(run.code, Some(2), "{args:?}: {}", run.report());
        assert!(run.stdout.is_empty(), "{args:?}: {}", run.report());
        assert_eq!(run.stderr.trim_end(), line, "{args:?}");
    }

    let symbol = impact_in(&fx, &["base", "--json"]);
    assert!(symbol.ok(), "{}", symbol.report());
    let total = &parse_json(&symbol.stdout)["total"];
    assert_eq!(*total, 2, "{}", symbol.report());
}
