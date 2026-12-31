//! `cairn search`: options, defaults, usage errors, exit codes, store and
//! bundle selection, callers and kind (FR-001, FR-011).

mod common;

use std::path::PathBuf;

use common::{Run, run_cairn};
use serde_json::Value;

/// A temp home with a workspace: Python sources under `ws/repo`, the store at
/// `ws/store.kg` and its default knowledge bundle at `ws/.knowledge`.
struct Ws {
    home: PathBuf,
    root: PathBuf,
    db: String,
    knowledge: String,
}

impl Ws {
    fn new(tag: &str) -> Ws {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let home = cairn_store::paths::resolve_path(&std::env::temp_dir())
            .join(format!("cairn-{tag}-{}-{nanos}", std::process::id()));
        let root = home.join("ws");
        std::fs::create_dir_all(root.join("repo/.git")).expect("repo marker");
        let text = |path: PathBuf| path.to_str().expect("utf8 path").to_string();
        Ws {
            db: text(root.join("store.kg")),
            knowledge: text(root.join(".knowledge")),
            home,
            root,
        }
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.root.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(path, text).expect("write");
    }

    fn cairn(&self, args: &[&str]) -> Run {
        run_cairn(
            &self.home,
            Some(&self.root),
            &[] as &[(&str, &str)],
            args,
            None,
        )
    }

    fn ok(&self, args: &[&str]) -> Run {
        let run = self.cairn(args);
        assert!(run.ok(), "{args:?}: {}", run.report());
        run
    }

    /// Index `ws/repo` into the store, then run `cairn embed`.
    fn build(&self) {
        let root = self.root.to_str().expect("utf8 root");
        self.ok(&["index", "--workspace", root, "--db", &self.db]);
        self.ok(&["embed", "--db", &self.db]);
    }

    /// Import every document under `ws/docs` into the bundle.
    fn import(&self) {
        let docs = self.root.join("docs");
        let docs = docs.to_str().expect("utf8 docs");
        self.ok(&[
            "knowledge",
            "import",
            docs,
            "--db",
            &self.db,
            "--knowledge",
            &self.knowledge,
        ]);
    }

    fn search(&self, args: &[&str]) -> Run {
        let mut all = vec!["search"];
        all.extend_from_slice(args);
        all.extend(["--db", &self.db]);
        self.cairn(&all)
    }
}

impl Drop for Ws {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

/// The `   id ID · …` value of every hit block, in rank order.
fn ids(stdout: &str) -> Vec<String> {
    stdout
        .lines()
        .filter_map(|line| line.strip_prefix("   id "))
        .filter_map(|rest| rest.split(" · ").next())
        .map(str::to_string)
        .collect()
}

/// The `RANK. [LAYER] …` first line of every hit block, in rank order.
fn hit_lines(stdout: &str) -> Vec<&str> {
    stdout
        .lines()
        .filter(|line| {
            line.split_once(". [")
                .is_some_and(|(rank, _)| rank.chars().all(|c| c.is_ascii_digit()))
        })
        .collect()
}

fn json(run: &Run) -> Value {
    serde_json::from_str(&run.stdout)
        .unwrap_or_else(|e| panic!("stdout is not one JSON document ({e}): {}", run.report()))
}

fn memory(title: &str, body: &str) -> String {
    format!(
        "---\ntype: tribal-decision\ntitle: {title}\nmemory_tier: tribal\nmemory_type: decision\nmemory_stance: preferred\n---\n{body}\n"
    )
}

/// One item per layer and docs store, each holding `word`.
fn seed_every_layer(ws: &Ws, bundle: &str, word: &str) {
    ws.write(
        &format!("repo/{word}.py"),
        &format!("def {word}_post():\n    return 1\n"),
    );
    ws.write(
        "docs/guide.md",
        &format!("# Guide\n\n## Posting\n\nEvery {word} entry balances.\n"),
    );
    ws.write(
        &format!("{bundle}/knowledge/decision/policy.md"),
        &format!("---\ntype: Decision\ntitle: The {word} policy\n---\nClose the {word} monthly.\n"),
    );
    ws.write(
        &format!("{bundle}/wiki/pages/overview.md"),
        &format!("---\ntype: Wiki\ntitle: The {word} overview\n---\nThe {word} module.\n"),
    );
    ws.write(
        &format!("{bundle}/memory/tribal/rule.md"),
        &memory(
            &format!("The {word} rule"),
            &format!("The {word} closes at month end."),
        ),
    );
}

#[test]
fn plain_search_spans_every_layer_in_hybrid_mode() {
    let ws = Ws::new("search-plain");
    let root = ws.root.to_str().expect("utf8 root").to_string();
    ws.write("repo/mod.py", "def post_ledger():\n    return 1\n");
    ws.ok(&["index", "--workspace", &root]);
    ws.ok(&["embed"]);
    let config = json(&ws.ok(&["config", "--json"]));
    let bundle = config["knowledge"].as_str().expect("knowledge path");
    let bundle = PathBuf::from(bundle);
    let place = |rel: &str, text: &str| {
        let path = bundle.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(path, text).expect("write");
    };
    ws.write(
        "docs/guide.md",
        "# Guide\n\n## Posting\n\nEvery ledger entry balances.\n",
    );
    ws.ok(&["knowledge", "import", "docs"]);
    place(
        "knowledge/decision/policy.md",
        "---\ntype: Decision\ntitle: Policy\n---\nClose the ledger monthly.\n",
    );
    place(
        "wiki/pages/overview.md",
        "---\ntype: Wiki\ntitle: Overview\n---\nThe ledger module.\n",
    );
    place(
        "memory/tribal/rule.md",
        &memory("Rule", "Post through `post_ledger`."),
    );

    let run = ws.cairn(&["search", "ledger"]);
    assert_eq!(run.code, Some(0), "{}", run.report());
    let hits = hit_lines(&run.stdout);
    assert_eq!(
        run.stdout.lines().next(),
        Some(
            format!(
                "=== search: \"ledger\" (scope all, mode hybrid, {} hit(s)) ===",
                hits.len()
            )
            .as_str()
        ),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("wiki/pages/"), "{}", run.stdout);
    for layer in ["[code]", "[docs]", "[memory]"] {
        assert!(
            hits.iter().any(|line| line.contains(layer)),
            "{layer}: {}",
            run.stdout
        );
    }
}

#[test]
fn limit_defaults_to_twenty_and_holds_at_one_and_one_thousand() {
    let ws = Ws::new("search-limit");
    let source: String = (0..1100)
        .map(|n| format!("def widget_{n:04}():\n    return {n}\n\n\n"))
        .collect();
    ws.write("repo/mod.py", &source);
    let root = ws.root.to_str().expect("utf8 root").to_string();
    ws.ok(&["index", "--workspace", &root, "--db", &ws.db]);
    for (limit, expected) in [(None, 20), (Some("1"), 1), (Some("1000"), 1000)] {
        let mut args = vec!["widget", "--mode", "keyword", "--scope", "code"];
        if let Some(limit) = limit {
            args.extend(["--limit", limit]);
        }
        let run = ws.search(&args);
        assert_eq!(run.code, Some(0), "{limit:?}: {}", run.report());
        assert_eq!(ids(&run.stdout).len(), expected, "{limit:?}");
        assert!(
            run.stdout.starts_with(&format!(
                "=== search: \"widget\" (scope code, mode keyword, {expected} hit(s)) ==="
            )),
            "{limit:?}: {}",
            run.stdout.lines().next().unwrap_or_default()
        );
    }
}

#[test]
fn malformed_values_exit_two_naming_the_flag() {
    let ws = Ws::new("search-malformed");
    ws.write("repo/mod.py", "def post_ledger():\n    return 1\n");
    ws.build();
    let cases: &[(&[&str], &[&str])] = &[
        (&[""], &["query must not be empty"]),
        (&["   "], &["query must not be empty"]),
        (
            &["ledger", "--mode", "fuzzy"],
            &["--mode", "hybrid", "semantic", "keyword"],
        ),
        (
            &["ledger", "--scope", "web"],
            &["--scope", "code", "docs", "memory", "all"],
        ),
        (&["ledger", "--limit", "0"], &["--limit", "1..=1000"]),
        (&["ledger", "--limit", "1001"], &["--limit", "1..=1000"]),
        (&["ledger", "--limit", "ten"], &["--limit"]),
        (
            &["ledger", "--threshold", "-0.1"],
            &["--threshold", "0.0 to 1.0"],
        ),
        (
            &["ledger", "--threshold", "1.5"],
            &["--threshold", "0.0 to 1.0"],
        ),
        (
            &["ledger", "--threshold", "NaN"],
            &["--threshold", "0.0 to 1.0"],
        ),
        (
            &["ledger", "--threshold", "inf"],
            &["--threshold", "0.0 to 1.0"],
        ),
    ];
    for (args, named) in cases {
        for json_flag in [None, Some("--json")] {
            let mut all = args.to_vec();
            all.extend(json_flag);
            let run = ws.search(&all);
            assert_eq!(run.code, Some(2), "{all:?}: {}", run.report());
            assert!(run.stdout.is_empty(), "{all:?}: {}", run.report());
            for needle in *named {
                assert!(run.stderr.contains(needle), "{all:?}: {}", run.report());
            }
        }
    }
    for threshold in ["0", "1"] {
        let run = ws.search(&["ledger", "--threshold", threshold]);
        assert_ne!(run.code, Some(2), "{threshold}: {}", run.report());
    }
}

#[test]
fn only_the_listed_options_are_accepted() {
    let ws = Ws::new("search-options");
    ws.write("repo/mod.py", "def post_ledger():\n    return 1\n");
    ws.build();
    for unknown in [
        "--refresh",
        "--no-refresh",
        "--compact",
        "--rerank",
        "--all-repos",
    ] {
        let run = ws.search(&["ledger", unknown]);
        assert_eq!(run.code, Some(2), "{unknown}: {}", run.report());
        assert!(run.stdout.is_empty(), "{unknown}: {}", run.report());
        assert!(
            run.stderr
                .contains(&format!("unexpected argument '{unknown}'")),
            "{unknown}: {}",
            run.report()
        );
    }
    let valid: &[&[&str]] = &[
        &[
            "ledger",
            "--mode",
            "keyword",
            "--scope",
            "code",
            "--limit",
            "5",
            "--threshold",
            "0.5",
            "--no-cache",
            "--include-callers",
            "--kind",
            "function",
            "--json",
            "--knowledge",
            &ws.knowledge,
        ],
        &[
            "ledger",
            "--mode",
            "semantic",
            "--scope",
            "memory",
            "--tier",
            "tribal",
            "--as-of",
            "2026-06-01",
            "--include-superseded",
        ],
        &["ledger", "--mode", "hybrid", "--scope", "docs"],
        &["ledger", "--scope", "all"],
    ];
    for args in valid {
        let run = ws.search(args);
        assert_ne!(run.code, Some(2), "{args:?}: {}", run.report());
    }
}

#[test]
fn no_hit_search_says_so_and_exits_one_in_text_and_json() {
    let ws = Ws::new("search-nohit");
    ws.write("repo/mod.py", "def post_ledger():\n    return 1\n");
    ws.build();
    let empty = "No results for 'zzqvoid'.\nNo symbol name contains 'zzqvoid'. If the code calls it \
                 something else, ask the user to confirm, then run `cairn term add \"zzqvoid\" \
                 --code <code word>`.\n";
    let text = ws.search(&["zzqvoid"]);
    assert_eq!(text.code, Some(1), "{}", text.report());
    assert!(text.stdout.is_empty(), "{}", text.report());
    assert_eq!(text.stderr, empty, "{}", text.report());

    let doc = ws.search(&["zzqvoid", "--json"]);
    assert_eq!(doc.code, Some(1), "{}", doc.report());
    assert_eq!(
        json(&doc)["hits"],
        serde_json::json!([]),
        "{}",
        doc.report()
    );
    assert_eq!(doc.stderr, empty, "{}", doc.report());
}

#[test]
fn missing_store_exits_one_and_creates_nothing() {
    let ws = Ws::new("search-nostore");
    let central = json(&ws.ok(&["config", "--json"]));
    let central = central["db"].as_str().expect("db path").to_string();
    let given = ws.home.join("fresh").join("new.kg");
    std::fs::create_dir_all(given.parent().expect("parent")).expect("store dir");
    let given = given.to_str().expect("utf8").to_string();

    for (db, search) in [
        (central.as_str(), ws.cairn(&["search", "ledger"])),
        (
            given.as_str(),
            ws.cairn(&["search", "ledger", "--db", &given]),
        ),
    ] {
        assert_eq!(search.code, Some(1), "{db}: {}", search.report());
        assert!(search.stdout.is_empty(), "{db}: {}", search.report());
        let callers = ws.cairn(&["callers", "ledger", "--db", db]);
        assert_eq!(search.stderr, callers.stderr, "{db}");
        assert!(
            search
                .stderr
                .contains(&format!("no graph DB at {db} — run `cairn index` first")),
            "{db}: {}",
            search.report()
        );
        assert!(!std::path::Path::new(db).exists(), "{db} was created");
    }
}

#[test]
fn db_and_knowledge_choose_the_store_and_bundle_searched() {
    let first = Ws::new("search-first");
    let second = Ws::new("search-second");
    for (ws, word) in [(&first, "alphaword"), (&second, "betaword")] {
        seed_every_layer(ws, ".knowledge", word);
        ws.build();
        ws.import();
    }
    let elsewhere = |word: &str, as_json: bool| {
        let mut args = vec![
            "search",
            word,
            "--db",
            &second.db,
            "--knowledge",
            &second.knowledge,
        ];
        if as_json {
            args.push("--json");
        }
        first.cairn(&args)
    };

    let found = elsewhere("betaword", true);
    assert_eq!(found.code, Some(0), "{}", found.report());
    let doc = json(&found);
    let hits = doc["hits"].as_array().expect("hits");
    let layers: std::collections::BTreeSet<&str> = hits
        .iter()
        .map(|hit| hit["layer"].as_str().expect("layer"))
        .collect();
    assert_eq!(
        layers.into_iter().collect::<Vec<_>>(),
        ["code", "docs", "memory"],
        "{}",
        found.stdout
    );
    for hit in hits {
        let text = hit.to_string();
        assert!(text.contains("betaword"), "{hit}");
        assert!(!text.contains("alphaword"), "{hit}");
    }
    assert!(
        hits.iter()
            .any(|hit| hit["kind"] == "function" && hit["name"] == "betaword_post"),
        "{}",
        found.stdout
    );

    let missed = elsewhere("alphaword", false);
    assert_eq!(missed.code, Some(1), "{}", missed.report());
    assert!(missed.stdout.is_empty(), "{}", missed.report());
}

/// `ledger_core` has seven callers, two precise callees and one call to a
/// method two classes define; `ledger_idle` has no edge.
const CALLER_SOURCE: &str = "\
class Left:
    def dup(self):
        return 1


class Right:
    def dup(self):
        return 2


def helper_one():
    return 1


def helper_two():
    return 2


def ledger_core(item):
    helper_one()
    helper_two()
    item.dup()


def ledger_idle():
    return 0


def caller_1():
    ledger_core(None)


def caller_2():
    ledger_core(None)


def caller_3():
    ledger_core(None)


def caller_4():
    ledger_core(None)


def caller_5():
    ledger_core(None)


def caller_6():
    ledger_core(None)


def caller_7():
    ledger_core(None)
";

/// The `callers:` and `callees:` lines of the hit block whose first line names `name`.
fn neighbor_lines<'a>(stdout: &'a str, name: &str) -> Vec<&'a str> {
    let mut lines = Vec::new();
    let mut inside = false;
    for line in stdout.lines() {
        if hit_lines(line).len() == 1 {
            inside = line.contains(&format!("function {name} "));
            continue;
        }
        if inside && (line.starts_with("   callers: ") || line.starts_with("   callees: ")) {
            lines.push(line);
        }
    }
    lines
}

#[test]
fn include_callers_attaches_up_to_five_callers_and_callees() {
    let ws = Ws::new("search-callers");
    ws.write("repo/mod.py", CALLER_SOURCE);
    ws.build();
    let base = ["ledger", "--scope", "code", "--mode", "keyword"];

    let mut with = base.to_vec();
    with.push("--include-callers");
    let run = ws.search(&with);
    assert_eq!(run.code, Some(0), "{}", run.report());
    let core = neighbor_lines(&run.stdout, "ledger_core");
    assert_eq!(core.len(), 2, "{}", run.stdout);
    let callers = core[0].strip_prefix("   callers: ").expect("callers line");
    assert_eq!(callers.split(", ").count(), 5, "{}", run.stdout);
    assert_eq!(
        core[1], "   callees: function helper_one (mod.py), function helper_two (mod.py)",
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("dup"), "{}", run.stdout);
    assert!(
        neighbor_lines(&run.stdout, "ledger_idle").is_empty(),
        "{}",
        run.stdout
    );

    with.push("--json");
    let doc = json(&ws.search(&with));
    let hits = doc["hits"].as_array().expect("hits");
    let by_name = |name: &str| {
        hits.iter()
            .find(|hit| hit["name"] == name)
            .unwrap_or_else(|| panic!("{name} missing: {doc}"))
    };
    let names = |list: &Value| -> Vec<String> {
        list.as_array()
            .expect("neighbor list")
            .iter()
            .map(|n| n["name"].as_str().expect("name").to_string())
            .collect()
    };
    let core = by_name("ledger_core");
    assert_eq!(names(&core["callers"]).len(), 5, "{core}");
    assert_eq!(
        names(&core["callees"]),
        ["helper_one", "helper_two"],
        "{core}"
    );
    let idle = by_name("ledger_idle");
    assert!(names(&idle["callers"]).is_empty() && names(&idle["callees"]).is_empty());

    let without = ws.search(&base);
    assert!(
        !without.stdout.contains("   callers: ") && !without.stdout.contains("   callees: "),
        "{}",
        without.stdout
    );
    let mut plain_json = base.to_vec();
    plain_json.push("--json");
    let doc = json(&ws.search(&plain_json));
    for hit in doc["hits"].as_array().expect("hits") {
        assert!(
            hit.get("callers").is_none() && hit.get("callees").is_none(),
            "{hit}"
        );
    }
}

#[test]
fn kind_keeps_only_code_hits_of_that_kind() {
    let ws = Ws::new("search-kind");
    ws.write(
        "repo/mod.py",
        "class Ledger:\n    pass\n\n\ndef post_ledger():\n    return 1\n",
    );
    ws.build();
    let store = rusqlite::Connection::open(&ws.db).expect("store");
    cairn_query::tools_flow::record_answer_text(
        &store,
        &cairn_query::tools_km::Bundle::new(&ws.knowledge),
        "search",
        "ledger",
        "`post_ledger`",
    )
    .expect("path recorded");
    drop(store);

    let kinds = |doc: &Value| -> Vec<(String, String)> {
        doc["hits"]
            .as_array()
            .expect("hits")
            .iter()
            .map(|hit| {
                (
                    hit["kind"].as_str().expect("kind").to_string(),
                    hit["name"].as_str().expect("name").to_string(),
                )
            })
            .collect()
    };
    let searched = |extra: &[&str]| -> Value {
        let mut args = vec!["ledger", "--scope", "code", "--json"];
        args.extend_from_slice(extra);
        let run = ws.search(&args);
        assert_eq!(run.code, Some(0), "{args:?}: {}", run.report());
        json(&run)
    };

    let path_answer = searched(&[]);
    assert!(path_answer["cached"].is_object(), "{path_answer}");
    assert_eq!(
        kinds(&path_answer),
        [("function".to_string(), "post_ledger".to_string())],
        "{path_answer}"
    );

    let class_only = [("class".to_string(), "Ledger".to_string())];
    let afresh = searched(&["--kind", "class", "--no-cache"]);
    assert_eq!(kinds(&afresh), class_only, "{afresh}");
    let with_cache = searched(&["--kind", "class"]);
    assert_eq!(kinds(&with_cache), class_only, "{with_cache}");
    assert_eq!(with_cache, afresh);

    let path_again = searched(&[]);
    assert_eq!(
        path_again["cached"]["reused"].as_u64(),
        path_answer["cached"]["reused"]
            .as_u64()
            .map(|reused| reused + 1),
        "a kind miss must not count a reuse: {path_answer}\n{path_again}"
    );
}

#[test]
fn include_callers_and_kind_outside_scope_code_exit_two() {
    let ws = Ws::new("search-codeonly");
    ws.write("repo/mod.py", "def post_ledger():\n    return 1\n");
    ws.build();
    for (args, message) in [
        (
            vec!["ledger", "--include-callers"],
            "Error: --include-callers applies to --scope code only\n",
        ),
        (
            vec!["ledger", "--kind", "function", "--scope", "docs"],
            "Error: --kind applies to --scope code only\n",
        ),
    ] {
        let run = ws.search(&args);
        assert_eq!(run.code, Some(2), "{args:?}: {}", run.report());
        assert_eq!(run.stderr, message, "{args:?}");
        assert!(run.stdout.is_empty(), "{args:?}: {}", run.report());
    }
}
