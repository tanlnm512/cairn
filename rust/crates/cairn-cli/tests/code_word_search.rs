//! `cairn search` over code, end to end: several words, one name, filters and a stable order.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{Fixture, Run, run_cairn};
use serde_json::{Value, json};

type Env<'a> = [(&'a str, &'a str)];

/// A workspace whose one repository holds `files`.
fn project(tag: &str, files: &[(&str, &str)]) -> Fixture {
    let fx = Fixture::new(tag);
    std::fs::remove_file(fx.repo.join("mod.py")).expect("remove the default source");
    for (path, text) in files {
        write(&fx.repo.join(path), text);
    }
    fx
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
    std::fs::write(path, text).expect("write");
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("folder");
    for entry in std::fs::read_dir(from).expect("folder to copy") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy");
        }
    }
}

fn recorded() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/split-search")
}

/// The recorded project with its older index, which still holds code vectors, and its bundle.
fn baseline(tag: &str) -> Fixture {
    let mut fx = project(tag, &[]);
    copy_tree(&recorded().join("project"), &fx.repo);
    copy_tree(&recorded().join("bundle"), &fx.ws.join(".knowledge"));
    let index = fx.ws.join("index.kg");
    std::fs::copy(recorded().join("baseline.kg"), &index).expect("copy index");
    fx.db = index.to_str().expect("utf8 db path").to_string();
    fx
}

fn cairn(fx: &Fixture, env: &Env, args: &[&str]) -> Run {
    run_cairn(&fx.home, Some(&fx.ws), env, args, None)
}

fn build(fx: &Fixture, db: &str) {
    let workspace = fx.ws.to_str().expect("utf8 workspace");
    let run = cairn(fx, &[], &["build", "--workspace", workspace, "--db", db]);
    assert!(run.ok(), "{}", run.report());
}

fn search(fx: &Fixture, env: &Env, options: &[&str], query: &str) -> Run {
    let args = [&["search", "--db", &fx.db], options, &["--", query]].concat();
    cairn(fx, env, &args)
}

fn answer(run: &Run) -> Value {
    assert_eq!(run.code, Some(0), "{}", run.report());
    serde_json::from_str(&run.stdout)
        .unwrap_or_else(|e| panic!("stdout is not one JSON document ({e}): {}", run.report()))
}

/// The hits of a code search that must answer.
fn code_hits(fx: &Fixture, options: &[&str], query: &str) -> Vec<Value> {
    let options = [&["--scope", "code", "--json"], options].concat();
    let doc = answer(&search(fx, &[], &options, query));
    doc["hits"].as_array().expect("hits list").clone()
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key]
        .as_str()
        .unwrap_or_else(|| panic!("no {key} in {value}"))
}

fn names(list: &[Value]) -> Vec<&str> {
    list.iter().map(|hit| text(hit, "name")).collect()
}

fn via(hit: &Value) -> Vec<&str> {
    let lists = hit["via"].as_array().expect("via");
    lists.iter().filter_map(Value::as_str).collect()
}

#[test]
fn several_words_find_every_spelling_and_place() {
    let fx = project(
        "words-spellings",
        &[
            (
                "web.ts",
                "export function deleteArticle() {}\nexport function parseHTTPRequest() {}\n",
            ),
            (
                "store.py",
                "def delete_article():\n    return 1\n\n\ndef удалить_черновик():\n    return 1\n",
            ),
            (
                "billing.py",
                "class Ledger:\n    def recalculate(self):\n        return 1\n",
            ),
            ("warehouse/stock.py", "def refresh():\n    return 1\n"),
            (
                "jobs.py",
                "def tidy():\n    \"\"\"Expire the stale coupons.\"\"\"\n    return 1\n",
            ),
        ],
    );
    build(&fx, &fx.db);

    let cases: [(&str, &[&str]); 7] = [
        ("delete article", &["deleteArticle", "delete_article"]),
        ("DELETE Article", &["deleteArticle", "delete_article"]),
        ("parse http request", &["parseHTTPRequest"]),
        ("черновик удалить", &["удалить_черновик"]),
        // Only the first word of each of these is anywhere: in one qualified name, path or doc.
        ("ledger zzqx", &["recalculate"]),
        ("warehouse zzqx", &["refresh"]),
        ("coupons zzqx", &["tidy"]),
    ];
    for (query, expected) in cases {
        let found = code_hits(&fx, &[], query);
        for name in expected {
            assert!(names(&found).contains(name), "{query}: {name} in {found:?}");
        }
        for hit in &found {
            assert_eq!(via(hit), ["keyword"], "{query}: {hit}");
        }
    }
}

#[test]
fn more_and_rarer_words_rank_higher() {
    // Weakest first in the file, so that the order of the source cannot pass for the ranking.
    let names_in_order = [
        "refund_history_log",
        "refund_invoice_log",
        "refund_invoice_receipt",
        "ledger_alpha",
        "ledger_beta",
        "ledger_gamma",
        "ledger_delta",
        "ledger_epsilon",
        "quorum_zeta",
    ];
    let source: String = names_in_order
        .iter()
        .map(|name| format!("def {name}():\n    return 1\n\n\n"))
        .collect();
    let fx = project("words-rank", &[("app.py", &source)]);
    build(&fx, &fx.db);

    assert_eq!(
        names(&code_hits(&fx, &[], "refund invoice receipt")),
        [
            "refund_invoice_receipt",
            "refund_invoice_log",
            "refund_history_log"
        ]
    );
    assert_eq!(
        names(&code_hits(&fx, &[], "ledger quorum")),
        [
            "quorum_zeta",
            "ledger_alpha",
            "ledger_beta",
            "ledger_gamma",
            "ledger_delta",
            "ledger_epsilon"
        ]
    );
}

#[test]
fn single_names_keep_their_hits_and_exact_names_lead() {
    let fx = baseline("words-single");
    let answers = std::fs::read_to_string(recorded().join("answers/code.json")).expect("answers");
    let answers: Vec<Value> = serde_json::from_str(&answers).expect("answers are JSON");
    let place = |hit: &Value| {
        format!(
            "{} {} {}",
            text(hit, "kind"),
            text(hit, "name"),
            text(hit, "location")
        )
    };

    let mut repeated = 0;
    for case in &answers {
        let args: Vec<&str> = case["args"]
            .as_array()
            .expect("args")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        let query = *args.last().expect("query");
        if !args.contains(&"keyword") || query.contains(' ') {
            continue;
        }
        repeated += 1;
        let before = case["json"]["hits"].as_array().expect("recorded hits");
        let now = code_hits(&fx, &["--mode", "keyword", "--limit", "100"], query);
        if query.contains('*') {
            assert_eq!(&now, before, "{query}");
        } else {
            let now: Vec<String> = now.iter().map(place).collect();
            for hit in before {
                assert!(now.contains(&place(hit)), "{query}: {} lost", place(hit));
            }
        }
    }
    assert_eq!(repeated, 11, "recorded single-word searches");

    for (query, name) in [
        ("delete_article", "delete_article"),
        ("ArticleService.delete_article", "delete_article"),
        ("deleteArticle", "deleteArticle"),
        ("ArticleClient.deleteArticle", "deleteArticle"),
        ("parseHTTPRequest", "parseHTTPRequest"),
    ] {
        let found = code_hits(&fx, &["--limit", "100"], query);
        assert_eq!(text(&found[0], "name"), name, "{query}: {found:?}");
    }
    let found = code_hits(&fx, &[], "delete_article");
    let voted = found
        .iter()
        .position(|hit| via(hit).contains(&"memory"))
        .expect("the memory still votes");
    assert_eq!(text(&found[voted], "name"), "delete_article_cache");
    assert!(voted > 0, "{found:?}");
}

#[test]
fn hybrid_and_keyword_give_the_same_code_hits() {
    let fx = baseline("words-modes");
    let stored: i64 = rusqlite::Connection::open(&fx.db)
        .expect("index")
        .query_row("SELECT COUNT(*) FROM embeddings", [], |row| row.get(0))
        .expect("count");
    assert!(stored > 0, "the older index holds code vectors");

    for query in [
        "delete",
        "deleteArticle",
        "delete article",
        "parse http request",
        "удалить черновик",
    ] {
        let mut answers = Vec::new();
        for mode in ["hybrid", "keyword"] {
            for threshold in [&[][..], &["--threshold", "1.0"]] {
                let options = [&["--mode", mode][..], threshold].concat();
                let found = code_hits(&fx, &options, query);
                assert!(!found.is_empty(), "{query} {options:?}");
                for hit in &found {
                    let lists = via(hit);
                    assert!(lists.contains(&"keyword"), "{query} {options:?}: {hit}");
                    assert!(!lists.contains(&"vector"), "{query} {options:?}: {hit}");
                }
                let ids: Vec<String> = found.iter().map(|hit| text(hit, "id").into()).collect();
                answers.push(ids);
            }
        }
        assert!(
            answers.windows(2).all(|pair| pair[0] == pair[1]),
            "{query}: {answers:?}"
        );
    }
}

/// One `Harbor` symbol of every kind the parsers produce, and a function with a caller and a callee.
const HARBOR: [(&str, &str); 6] = [
    (
        "harbor_dock.py",
        "class HarborLedger:\n    def harbor_settle(self):\n        return 1\n\n\n\
         def harbor_helper():\n    return 1\n",
    ),
    (
        "shapes.ts",
        "export interface HarborShape { side: number }\n\
         export type HarborMode = \"a\" | \"b\";\n\
         export const HARBOR_SIZE = 3;\n\
         export namespace HarborSpace { export const depth = 1; }\n",
    ),
    (
        "limits.rs",
        "pub const HARBOR_MAX: u32 = 1;\nmacro_rules! harbor_shout { () => {}; }\n",
    ),
    (
        "suit.php",
        "<?php\ntrait HarborGreets {}\nenum HarborSuit { case HarborHearts; }\n\
         class Box { public $harborLid; }\n",
    ),
    (
        "fly.dart",
        "mixin HarborFlyer {}\nextension HarborLoud on String {}\n",
    ),
    ("door.m", "@protocol HarborCloser\n- (void)close;\n@end\n"),
];

const QUAY: &str = "def quay_count_boxes():\n    return 1\n\n\n\
                    def quay_unload_crate():\n    return quay_count_boxes()\n\n\n\
                    def quay_morning_shift():\n    return quay_unload_crate()\n";

#[test]
fn filters_callers_terms_and_paths_work_with_several_words() {
    let files = [&HARBOR[..], &[("quay.py", QUAY)]].concat();
    let fx = project("words-filters", &files);
    build(&fx, &fx.db);

    let kinds = [
        ("class", "harbor ledger", "HarborLedger"),
        ("constant", "harbor max", "HARBOR_MAX"),
        ("enum", "harbor suit", "HarborSuit"),
        ("enum_case", "harbor hearts", "HarborHearts"),
        ("extension", "harbor loud", "HarborLoud"),
        ("function", "harbor helper", "harbor_helper"),
        ("interface", "harbor shape", "HarborShape"),
        ("macro", "harbor shout", "harbor_shout"),
        ("method", "harbor settle", "harbor_settle"),
        ("mixin", "harbor flyer", "HarborFlyer"),
        ("module", "harbor dock", "harbor_dock"),
        ("namespace", "harbor space", "HarborSpace"),
        ("property", "harbor lid", "harborLid"),
        ("protocol", "harbor closer", "HarborCloser"),
        ("trait", "harbor greets", "HarborGreets"),
        ("type", "harbor mode", "HarborMode"),
        ("variable", "harbor size", "HARBOR_SIZE"),
    ];
    let conn = rusqlite::Connection::open(&fx.db).expect("index");
    let mut stmt = conn
        .prepare("SELECT DISTINCT kind FROM symbols ORDER BY kind")
        .expect("prepare");
    let indexed: Vec<String> = stmt
        .query_map([], |row| row.get(0))
        .expect("kinds")
        .map(|kind| kind.expect("kind"))
        .collect();
    assert_eq!(indexed, kinds.map(|(kind, _, _)| kind));
    for (kind, query, name) in kinds {
        let found = code_hits(&fx, &["--kind", kind], query);
        assert_eq!(text(&found[0], "name"), name, "{kind}: {found:?}");
        for hit in &found {
            assert_eq!(text(hit, "kind"), kind, "{query}: {hit}");
        }
    }

    let found = code_hits(&fx, &["--include-callers"], "unload crate");
    assert_eq!(text(&found[0], "name"), "quay_unload_crate", "{found:?}");
    for (key, name) in [
        ("callers", "quay_morning_shift"),
        ("callees", "quay_count_boxes"),
    ] {
        let neighbors = found[0][key].as_array().expect(key);
        assert_eq!(names(neighbors), [name], "{key}");
    }

    let unknown = search(&fx, &[], &["--scope", "code"], "big parcel");
    assert_eq!(unknown.code, Some(1), "{}", unknown.report());
    let added = cairn(
        &fx,
        &[],
        &["term", "add", "parcel", "--code", "crate", "--db", &fx.db],
    );
    assert!(added.ok(), "{}", added.report());
    let found = code_hits(&fx, &[], "big parcel");
    assert_eq!(names(&found), ["quay_unload_crate"]);

    let bundle = cairn_query::tools_km::Bundle::new(fx.ws.join(".knowledge"));
    cairn_query::tools_flow::record_answer_text(
        &conn,
        &bundle,
        "search",
        "harbor morning routine",
        "`quay_morning_shift` then `quay_count_boxes`",
    )
    .expect("path recorded");
    let found = code_hits(&fx, &[], "harbor morning routine");
    assert_eq!(names(&found), ["quay_morning_shift", "quay_count_boxes"]);
    for hit in &found {
        assert_eq!(via(hit), ["cache"], "{hit}");
    }
}

#[test]
fn hard_queries_never_fail() {
    let fx = project(
        "words-hard",
        &[(
            "app.py",
            "def load_article():\n    return 1\n\n\ndef is_a_draft():\n    return 1\n",
        )],
    );
    build(&fx, &fx.db);
    let index = || {
        let conn = rusqlite::Connection::open(&fx.db).expect("index");
        let mut stmt = conn
            .prepare(
                "SELECT s.id || s.kind || s.name || f.path FROM symbols s \
                 JOIN files f ON f.id = s.file_id ORDER BY s.id",
            )
            .expect("prepare");
        stmt.query_map([], |row| row.get::<_, String>(0))
            .expect("symbols")
            .map(|row| row.expect("symbol"))
            .collect::<Vec<_>>()
    };
    let before = index();

    let long = "article draft publish comment ".repeat(500);
    let unknown = "zzyzxqv";
    for query in [
        unknown,
        "the of and to",
        "??? !!! ---",
        "\"((load [article\\ ' } {",
        "load AND OR NOT NEAR( article",
        "a",
        "*",
        "%_",
        long.trim_end(),
    ] {
        for mode in ["hybrid", "keyword"] {
            let run = search(&fx, &[], &["--scope", "code", "--mode", mode], query);
            let empty = format!("No results for '{query}'.\n");
            match run.code {
                Some(0) => {
                    assert_ne!(query, unknown, "{}", run.report());
                    assert_eq!(run.stderr, "", "{query}");
                    assert_ne!(run.stdout, "", "{query}");
                }
                Some(1) => {
                    assert!(run.stderr.starts_with(&empty), "{query}: {}", run.report());
                    assert_eq!(run.stdout, "", "{query}");
                }
                _ => panic!("{query}: {}", run.report()),
            }
        }
    }
    assert_eq!(index(), before);
}

/// A download host that counts who connects and has nothing to give.
fn download_recorder() -> (String, Arc<AtomicUsize>) {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind loopback");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let requests = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&requests);
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            seen.fetch_add(1, Ordering::SeqCst);
            let _ = std::io::Read::read(&mut stream, &mut [0; 4096]);
            let _ = std::io::Write::write_all(
                &mut stream,
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    });
    (url, requests)
}

/// Every downloaded model folder below `dir`.
fn model_caches(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).expect("folder").flatten() {
        if entry.file_name().to_string_lossy().starts_with("models--") {
            found.push(entry.path());
        } else if entry.path().is_dir() {
            found.extend(model_caches(&entry.path()));
        }
    }
    found
}

#[test]
fn rerank_settings_change_nothing() {
    let fx = baseline("words-rerank");
    let (url, requests) = download_recorder();
    let hf_home = fx.home.join("hf");
    let hf_home = hf_home.to_str().expect("utf8 path");
    let downloads = [("HF_ENDPOINT", url.as_str()), ("HF_HOME", hf_home)];
    let answers = |switches: &Env| -> Vec<Vec<String>> {
        let env = [&downloads[..], switches].concat();
        ["delete article", "publish article", "parse http request"]
            .iter()
            .map(|query| {
                let options = ["--scope", "code", "--limit", "3", "--json"];
                let doc = answer(&search(&fx, &env, &options, query));
                let found = doc["hits"].as_array().expect("hits list");
                names(found).into_iter().map(str::to_string).collect()
            })
            .collect()
    };

    // An empty value leaves the choice to the config and switch files.
    let unset = [("CAIRN_RERANK", "")];
    let plain = answers(&unset);
    // The memories vote `delete_article_cache` to the top of both article queries.
    let expected: [&[&str]; 3] = [
        &["delete_article_cache", "delete_article", "deleteArticle"],
        &["delete_article_cache", "publish_article", "ArticleService"],
        &["parseHTTPRequest", "request"],
    ];
    assert_eq!(plain, expected);

    let by_env = [("CAIRN_RERANK", "1"), ("CAIRN_RERANK_MIN_MARGIN", "1")];
    assert_eq!(answers(&by_env), plain, "environment");

    let config = fx.home.join("config.json");
    let settings = json!({"CAIRN_RERANK": "1", "CAIRN_RERANK_MIN_MARGIN": "1"});
    write(&config, &settings.to_string());
    assert_eq!(answers(&unset), plain, "config.json");
    std::fs::remove_file(&config).expect("remove the config");

    write(&fx.home.join("rerank_enabled"), "");
    assert_eq!(answers(&unset), plain, "switch file");

    assert_eq!(requests.load(Ordering::SeqCst), 0, "download requests");
    assert_eq!(model_caches(&fx.home), Vec::<PathBuf>::new());
}

#[test]
fn ties_and_repeated_indexes_keep_one_order() {
    let source = "def userLoad():\n    return 1\n\n\ndef loadUser():\n    return 1\n";
    let files = ["d.py", "b.py", "e.py", "a.py", "c.py"].map(|file| (file, source));
    let fx = project("words-ties", &files);
    for title in ["Second rule", "First rule"] {
        write(
            &fx.ws.join(format!(".knowledge/memory/tribal/{title}.md")),
            &format!(
                "---\ntype: tribal-decision\ntitle: {title}\nmemory_tier: tribal\n\
                 memory_type: decision\n---\nLoad the user once, with loadUser.\n"
            ),
        );
    }
    let again = fx.ws.join("again.kg");
    let again = again.to_str().expect("utf8 db path");
    build(&fx, &fx.db);
    build(&fx, again);

    let ask = |db: &str| -> [String; 3] {
        [
            &["search", "--scope", "code", "--json", "load user"][..],
            &["search", "--json", "load user"],
            &["pack", "--task", "load user", "--budget", "2000"],
        ]
        .map(|args| {
            let run = cairn(&fx, &[], &[args, &["--db", db]].concat());
            assert!(run.ok(), "{args:?}: {}", run.report());
            run.stdout
        })
    };
    let places = |answer: &str| -> Vec<(String, String)> {
        let doc: Value = serde_json::from_str(answer).expect("JSON answer");
        doc["hits"]
            .as_array()
            .expect("hits list")
            .iter()
            .map(|hit| (text(hit, "title").into(), text(hit, "location").into()))
            .collect()
    };

    let first = ask(&fx.db);
    for _ in 0..3 {
        assert_eq!(ask(&fx.db), first);
    }
    let other = ask(again);
    assert_eq!(places(&other[0]), places(&first[0]), "code search");
    assert_eq!(places(&other[1]), places(&first[1]), "default search");
    assert_eq!(other[2], first[2], "pack");

    // All ten symbols tie, apart from those the memories vote for.
    let tied: Vec<(String, i64)> = code_hits(&fx, &[], "user load")
        .iter()
        .filter(|hit| !via(hit).contains(&"memory"))
        .map(|hit| {
            (
                text(hit, "file_path").into(),
                hit["line"].as_i64().expect("line"),
            )
        })
        .collect();
    let mut in_order = tied.clone();
    in_order.sort();
    assert!(tied.len() >= 5, "{tied:?}");
    assert_eq!(tied, in_order);
}
