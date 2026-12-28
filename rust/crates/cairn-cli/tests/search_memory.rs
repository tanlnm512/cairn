//! Memory inside `cairn search`: tribal memories re-rank the code hits they
//! name by a bounded vote, and the memory filters narrow memory hits as
//! recall did (FR-008, FR-009).

mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;

use common::{FakeServer, Run, run_cairn, unit};
use serde_json::{Value, json};

type Env = [(&'static str, String)];

const HASH: &Env = &[];

/// A temp home with a workspace: Python sources under `ws/repo`, the store at
/// `ws/store.kg` and its default knowledge bundle at `ws/.knowledge`.
struct Ws {
    home: PathBuf,
    root: PathBuf,
    db: String,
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
        Ws {
            db: root.join("store.kg").to_str().expect("utf8 db").to_string(),
            home,
            root,
        }
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.root.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(path, text).expect("write");
    }

    /// A memory file in the bundle, replacing any memory already there.
    fn only_memories(&self, memories: &[(&str, String)]) {
        let _ = std::fs::remove_dir_all(self.root.join(".knowledge/memory"));
        for (rel, text) in memories {
            self.write(&format!(".knowledge/memory/{rel}"), text);
        }
    }

    fn cairn(&self, env: &Env, args: &[&str]) -> Run {
        run_cairn(&self.home, Some(&self.root), env, args, None)
    }

    fn ok(&self, env: &Env, args: &[&str]) -> Run {
        let run = self.cairn(env, args);
        assert!(run.ok(), "{args:?}: {}", run.report());
        run
    }

    fn build(&self) {
        let root = self.root.to_str().expect("utf8 root");
        self.ok(HASH, &["build", "--workspace", root, "--db", &self.db]);
    }

    fn search(&self, env: &Env, args: &[&str]) -> Run {
        let mut all = vec!["search"];
        all.extend_from_slice(args);
        all.extend(["--db", &self.db]);
        self.cairn(env, &all)
    }

    fn found(&self, env: &Env, args: &[&str]) -> Value {
        let mut all = args.to_vec();
        all.push("--json");
        let run = self.search(env, &all);
        assert_eq!(run.code, Some(0), "{all:?}: {}", run.report());
        serde_json::from_str(&run.stdout)
            .unwrap_or_else(|e| panic!("not one JSON document ({e}): {}", run.report()))
    }
}

impl Drop for Ws {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

fn hits(doc: &Value) -> &Vec<Value> {
    doc["hits"].as_array().expect("hits list")
}

fn names(doc: &Value) -> Vec<String> {
    hits(doc)
        .iter()
        .filter_map(|hit| hit["name"].as_str().map(str::to_string))
        .collect()
}

fn hit<'a>(doc: &'a Value, name: &str) -> &'a Value {
    hits(doc)
        .iter()
        .find(|hit| hit["name"] == name)
        .unwrap_or_else(|| panic!("{name} missing: {doc}"))
}

fn score(hit: &Value) -> String {
    format!("{:.4}", hit["score"].as_f64().expect("score"))
}

/// Score to 4 decimals of every code hit, by name.
fn scores(doc: &Value) -> BTreeMap<String, f64> {
    hits(doc)
        .iter()
        .filter_map(|hit| Some((hit["name"].as_str()?.to_string(), hit["score"].as_f64()?)))
        .collect()
}

fn functions(names: &[&str]) -> String {
    names
        .iter()
        .map(|name| format!("def {name}():\n    return 1\n\n\n"))
        .collect()
}

fn toward(cos: f64, axis: usize) -> Vec<f64> {
    let mut values = vec![0.0; 8];
    values[0] = cos;
    values[axis] = (1.0 - cos * cos).max(0.0).sqrt();
    unit(&values)
}

/// An embedding stand-in: `query` lies on the query axis, a text holding a
/// needle at that needle's cosine, any other text orthogonal to the query.
fn stand_in(query: &'static str, near: &[(&'static str, f64, usize)]) -> FakeServer {
    let near = near.to_vec();
    FakeServer::with_responder(move |text| {
        if text == query {
            return toward(1.0, 1);
        }
        near.iter()
            .find(|(needle, _, _)| text.contains(needle))
            .map(|(_, cos, axis)| toward(*cos, *axis))
            .unwrap_or_else(|| toward(0.0, 7))
    })
}

fn memory(tier: &str, title: &str, extra: &str, body: &str) -> String {
    format!(
        "---\ntype: tribal-decision\ntitle: {title}\nmemory_tier: {tier}\nmemory_type: decision\n{extra}---\n{body}\n"
    )
}

fn tribal(title: &str, stance: &str, body: &str) -> String {
    let extra = if stance.is_empty() {
        String::new()
    } else {
        format!("memory_stance: {stance}\n")
    };
    memory("tribal", title, &extra, body)
}

/// The text block of the hit whose first line names `name`: its first line and the lines under it.
fn block<'a>(stdout: &'a str, name: &str) -> Vec<&'a str> {
    let mut lines = Vec::new();
    let mut inside = false;
    for line in stdout.lines() {
        let starts_hit = line
            .split_once(". [")
            .is_some_and(|(rank, _)| !rank.is_empty() && rank.chars().all(|c| c.is_ascii_digit()));
        if starts_hit {
            inside = line.contains(&format!(" {name}  "));
        } else if line.is_empty() {
            inside = false;
        }
        if inside {
            lines.push(line);
        }
    }
    lines
}

fn boost_lines<'a>(stdout: &'a str, name: &str) -> Vec<&'a str> {
    block(stdout, name)
        .into_iter()
        .filter(|line| line.starts_with("   boosted by "))
        .collect()
}

/// `ledger_open` (in `open.py`) ranks before `ledger_shut` (in `shut.py`) for
/// `ledger`: both match alike, so the path decides.
fn ab_store(tag: &str) -> Ws {
    let ws = Ws::new(tag);
    ws.write("repo/open.py", &functions(&["ledger_open"]));
    ws.write("repo/shut.py", &functions(&["ledger_shut"]));
    ws.build();
    ws
}

const SHUT_RULE: &str = "Shut the ledger through `ledger_shut`.";

#[test]
fn a_tribal_memory_lifts_the_code_hit_it_names() {
    let ws = ab_store("mem-lift");
    ws.only_memories(&[(
        "tribal/shut-rule.md",
        tribal("Shut rule", "preferred", SHUT_RULE),
    )]);
    let args = ["ledger", "--scope", "code"];

    let doc = ws.found(HASH, &args);
    assert_eq!(names(&doc), ["ledger_shut", "ledger_open"], "{doc}");
    let lifted = hit(&doc, "ledger_shut");
    assert_eq!(score(lifted), "0.0243", "{doc}");
    assert_eq!(
        lifted["boosted_by"],
        json!([{"id": "mem:memory/tribal/shut-rule", "title": "Shut rule", "stance": "preferred"}])
    );
    let other = hit(&doc, "ledger_open");
    assert_eq!(score(other), "0.0164", "{doc}");
    assert_eq!(other["boosted_by"], json!([]));

    let text = ws.search(HASH, &args);
    assert_eq!(
        boost_lines(&text.stdout, "ledger_shut"),
        ["   boosted by mem:memory/tribal/shut-rule \"Shut rule\" (stance preferred)"],
        "{}",
        text.stdout
    );
    assert!(
        boost_lines(&text.stdout, "ledger_open").is_empty(),
        "{}",
        text.stdout
    );
    assert_eq!(lifted["via"], json!(["keyword", "memory"]), "{doc}");
    assert!(
        block(&text.stdout, "ledger_shut")
            .iter()
            .any(|line| line.ends_with(" · score 0.0243 · via keyword+memory")),
        "{}",
        text.stdout
    );
}

#[test]
fn a_memory_naming_a_file_lifts_the_hits_in_it() {
    let ws = ab_store("mem-file");
    ws.only_memories(&[(
        "tribal/shut-file.md",
        tribal(
            "Shut file",
            "preferred",
            "Shutting the ledger lives in `shut.py`.",
        ),
    )]);
    let doc = ws.found(HASH, &["ledger", "--scope", "code"]);
    assert_eq!(names(&doc)[..2], ["ledger_shut", "ledger_open"], "{doc}");
    assert_eq!(
        hit(&doc, "ledger_shut")["boosted_by"][0]["id"],
        "mem:memory/tribal/shut-file"
    );
}

#[test]
fn memories_that_may_not_vote_leave_the_ranking_untouched() {
    let ws = ab_store("mem-novote");
    let args = ["ledger", "--scope", "code"];
    ws.only_memories(&[]);
    let unvoted = ws.found(HASH, &args);
    assert_eq!(names(&unvoted), ["ledger_open", "ledger_shut"], "{unvoted}");

    let cases: Vec<(&str, Vec<(&str, String)>)> = vec![
        (
            "raw",
            vec![("raw/r.md", memory("raw", "Raw", "", SHUT_RULE))],
        ),
        (
            "drafts",
            vec![("drafts/d.md", memory("drafts", "Draft", "", SHUT_RULE))],
        ),
        (
            "archived",
            vec![("archived/a.md", memory("archived", "Old", "", SHUT_RULE))],
        ),
        (
            "pending",
            vec![("pending/p.md", memory("pending", "Pending", "", SHUT_RULE))],
        ),
        (
            "contested",
            vec![("tribal/c.md", tribal("Contested", "contested", SHUT_RULE))],
        ),
        (
            "superseded",
            vec![
                (
                    "tribal/s-v1.md",
                    memory(
                        "tribal",
                        "Shut rule",
                        "memory_is_latest: false\n",
                        SHUT_RULE,
                    ),
                ),
                (
                    "tribal/s-v2.md",
                    tribal(
                        "Shut rule v2",
                        "preferred",
                        "The ledger shuts at month end.",
                    ),
                ),
            ],
        ),
        (
            "unresolved",
            vec![(
                "tribal/u.md",
                tribal(
                    "Unresolved",
                    "preferred",
                    "Shut the ledger through `ledger_shut` and `gone_ledger`.",
                ),
            )],
        ),
        (
            "no refs",
            vec![(
                "tribal/n.md",
                tribal("No refs", "preferred", "Shut the ledger at month end."),
            )],
        ),
    ];
    for (case, memories) in cases {
        ws.only_memories(&memories);
        let doc = ws.found(HASH, &args);
        assert_eq!(names(&doc), ["ledger_open", "ledger_shut"], "{case}: {doc}");
        assert_eq!(scores(&doc), scores(&unvoted), "{case}");
        for found in hits(&doc) {
            assert_eq!(found["boosted_by"], json!([]), "{case}: {found}");
            assert!(
                !found["via"]
                    .as_array()
                    .expect("via")
                    .contains(&json!("memory")),
                "{case}: {found}"
            );
        }
        let text = ws.search(HASH, &args);
        assert!(
            !text.stdout.contains("boosted by"),
            "{case}: {}",
            text.stdout
        );
    }
}

#[test]
fn a_tentative_memory_vote_counts_half() {
    let ws = Ws::new("mem-tentative");
    ws.write("repo/mod.py", &functions(&["ledger_dd", "ledger_cc"]));
    ws.build();
    ws.only_memories(&[]);
    let args = ["ledger", "--scope", "code"];
    let unvoted = ws.found(HASH, &args);
    assert_eq!(names(&unvoted), ["ledger_dd", "ledger_cc"], "{unvoted}");

    ws.only_memories(&[
        (
            "tribal/preferred.md",
            tribal(
                "Preferred rule",
                "preferred",
                "Close the ledger through `ledger_cc`.",
            ),
        ),
        (
            "tribal/tentative.md",
            tribal(
                "Tentative rule",
                "tentative",
                "Maybe the ledger of ledgers uses the `ledger_dd` ledger.",
            ),
        ),
    ]);
    let preferred = "mem:memory/tribal/preferred";
    let tentative = "mem:memory/tribal/tentative";
    let memories = ws.found(HASH, &["ledger", "--scope", "memory", "--mode", "keyword"]);
    let matched: Vec<&Value> = hits(&memories).iter().map(|hit| &hit["id"]).collect();
    assert_eq!(matched, [tentative, preferred], "{memories}");

    // Halved, the better-matching memory casts the smaller vote.
    let doc = ws.found(HASH, &args);
    assert_eq!(score(hit(&doc, "ledger_cc")), "0.0243", "{doc}");
    assert_eq!(score(hit(&doc, "ledger_dd")), "0.0245", "{doc}");
    assert_eq!(hit(&doc, "ledger_cc")["boosted_by"][0]["id"], preferred);
    assert_eq!(hit(&doc, "ledger_dd")["boosted_by"][0]["id"], tentative);
    let text = ws.search(HASH, &args);
    assert_eq!(
        boost_lines(&text.stdout, "ledger_dd"),
        [format!(
            "   boosted by {tentative} \"Tentative rule\" (stance tentative)"
        )],
        "{}",
        text.stdout
    );
}

#[test]
fn only_a_memory_matching_by_words_votes_on_code() {
    let server = stand_in("ledger", &[("Freeze the books", 0.95, 2)]);
    let env = server.env();
    let ws = Ws::new("mem-words");
    ws.write("repo/hold.py", &functions(&["ledger_hold"]));
    ws.write("repo/open.py", &functions(&["ledger_open"]));
    ws.write("repo/shut.py", &functions(&["ledger_shut"]));
    ws.build();
    ws.only_memories(&[
        (
            "tribal/shut-rule.md",
            tribal("Shut rule", "preferred", SHUT_RULE),
        ),
        (
            "tribal/freeze.md",
            tribal("Freeze rule", "preferred", "Freeze the books in `open.py`."),
        ),
    ]);
    ws.ok(&env, &["memory", "embed", "--db", &ws.db]);
    // Code vectors far from the query, as an older index holds them.
    let stored = rusqlite::Connection::open(&ws.db)
        .expect("store")
        .execute(
            "INSERT INTO embeddings (symbol_id, model, dim, vec, chunk) \
             SELECT symbols.id, model, dim, vec, name FROM symbols, memory_embeddings \
             WHERE doc_id LIKE '%shut-rule' AND chunk_index = 0",
            [],
        )
        .expect("code vectors");
    assert!(stored > 0);
    let close_in_meaning = ws.found(&env, &["ledger", "--scope", "memory", "--mode", "semantic"]);
    assert!(
        hits(&close_in_meaning)
            .iter()
            .any(|hit| hit["id"] == "mem:memory/tribal/freeze"),
        "{close_in_meaning}"
    );

    let args = ["ledger", "--scope", "code"];
    let doc = ws.found(&env, &args);
    assert_eq!(
        names(&doc),
        ["ledger_shut", "ledger_hold", "ledger_open"],
        "{doc}"
    );
    assert_eq!(
        hit(&doc, "ledger_shut")["boosted_by"],
        json!([{"id": "mem:memory/tribal/shut-rule", "title": "Shut rule", "stance": "preferred"}])
    );
    let meant = hit(&doc, "ledger_open");
    assert_eq!(meant["boosted_by"], json!([]), "{doc}");
    assert_eq!(meant["via"], json!(["keyword"]), "{doc}");
    let text = ws.search(&env, &args);
    assert!(
        !text.stdout.contains("mem:memory/tribal/freeze"),
        "{}",
        text.stdout
    );
}

#[test]
fn a_memory_vote_never_adds_a_hit_and_lifts_by_at_most_the_bound() {
    let ws = Ws::new("mem-bound");
    let mut names_list: Vec<String> = (0..60).map(|n| format!("widget_{n:02}")).collect();
    names_list.push("zebra_stripe".to_string());
    let refs: Vec<&str> = names_list.iter().map(String::as_str).collect();
    ws.write("repo/mod.py", &functions(&refs));
    ws.build();
    let voting = |tier: &str| {
        vec![
            (
                format!("{tier}/stripes.md"),
                memory(
                    tier,
                    "Stripes",
                    "",
                    "Every widget goes through `zebra_stripe` and `widget_07`.",
                ),
            ),
            (
                format!("{tier}/late.md"),
                memory(
                    tier,
                    "Late widgets",
                    "",
                    "The late widget work lives in `widget_31` and `widget_52`.",
                ),
            ),
        ]
    };
    let place = |tier: &str| {
        let memories = voting(tier);
        let borrowed: Vec<(&str, String)> = memories
            .iter()
            .map(|(rel, text)| (rel.as_str(), text.clone()))
            .collect();
        ws.only_memories(&borrowed);
    };
    let args = ["widget", "--scope", "code", "--limit", "100"];

    place("tribal");
    let voted = ws.found(HASH, &args);
    assert!(
        hits(&voted)
            .iter()
            .any(|hit| !hit["boosted_by"].as_array().expect("boosted_by").is_empty()),
        "no memory voted: {voted}"
    );
    place("archived");
    let unvoted = ws.found(HASH, &args);

    assert!(
        !names(&voted).contains(&"zebra_stripe".to_string()),
        "{voted}"
    );
    let before = scores(&unvoted);
    for (name, lifted) in scores(&voted) {
        let base = before.get(&name).copied().unwrap_or(0.0);
        assert!(
            lifted - base <= 0.0082,
            "{name} lifted from {base} to {lifted}"
        );
    }
}

#[test]
fn memory_votes_apply_only_to_code_on_one_store() {
    let ws = Ws::new("mem-onestore");
    ws.write("repo/open.py", &functions(&["ledger_open"]));
    ws.write("repo/shut.py", &functions(&["ledger_shut"]));
    let root = ws.root.to_str().expect("utf8 root").to_string();
    ws.ok(HASH, &["build", "--workspace", &root]);
    let config: Value =
        serde_json::from_str(&ws.ok(HASH, &["config", "--json"]).stdout).expect("config json");
    let bundle = PathBuf::from(config["knowledge"].as_str().expect("knowledge"));
    let rule = bundle.join("memory/tribal/shut-rule.md");
    std::fs::create_dir_all(rule.parent().expect("parent")).expect("memory dir");
    std::fs::write(&rule, tribal("Shut rule", "preferred", SHUT_RULE)).expect("memory");
    let search = |args: &[&str]| {
        let mut all = vec!["search", "ledger"];
        all.extend_from_slice(args);
        ws.cairn(HASH, &all)
    };

    let lifted = search(&["--scope", "code"]);
    assert_eq!(
        boost_lines(&lifted.stdout, "ledger_shut").len(),
        1,
        "{}",
        lifted.stdout
    );

    for scope in ["docs", "memory"] {
        let run = search(&["--scope", scope]);
        assert!(
            !run.stdout.contains("boosted by"),
            "{scope}: {}",
            run.stdout
        );
    }
    let all_stores = search(&["--scope", "code", "--all-stores", "--json"]);
    assert_eq!(all_stores.code, Some(0), "{}", all_stores.report());
    let doc: Value = serde_json::from_str(&all_stores.stdout).expect("json");
    assert_eq!(names(&doc), ["ledger_open", "ledger_shut"], "{doc}");
    for found in hits(&doc) {
        assert_eq!(found["boosted_by"], json!([]), "{found}");
    }
}

#[test]
fn every_memory_behind_a_lift_is_named() {
    let ws = ab_store("mem-named");
    ws.only_memories(&[
        (
            "tribal/shut-rule.md",
            tribal("Shut rule", "preferred", SHUT_RULE),
        ),
        (
            "tribal/shut-note.md",
            tribal("Shut note", "", "The ledger is shut by `ledger_shut`."),
        ),
    ]);
    let args = ["ledger", "--scope", "code"];
    let text = ws.search(HASH, &args);
    let mut lines = boost_lines(&text.stdout, "ledger_shut");
    lines.sort();
    assert_eq!(
        lines,
        [
            "   boosted by mem:memory/tribal/shut-note \"Shut note\" (stance none)",
            "   boosted by mem:memory/tribal/shut-rule \"Shut rule\" (stance preferred)",
        ],
        "{}",
        text.stdout
    );
    let doc = ws.found(HASH, &args);
    let mut boosters: Vec<Value> = hit(&doc, "ledger_shut")["boosted_by"]
        .as_array()
        .expect("boosted_by")
        .clone();
    boosters.sort_by_key(|booster| booster["id"].to_string());
    assert_eq!(
        boosters,
        [
            json!({"id": "mem:memory/tribal/shut-note", "title": "Shut note", "stance": null}),
            json!({"id": "mem:memory/tribal/shut-rule", "title": "Shut rule", "stance": "preferred"}),
        ]
    );
}

#[test]
fn memory_filters_narrow_memory_hits_as_recall_did() {
    let ws = Ws::new("mem-filters");
    ws.write("repo/mod.py", &functions(&["post_ledger"]));
    ws.build();
    ws.only_memories(&[
        (
            "tribal/kept.md",
            tribal("Kept", "", "The ledger closes monthly."),
        ),
        ("raw/raw.md", memory("raw", "Raw", "", "A ledger hunch.")),
        (
            "pending/draft.md",
            memory("pending", "Draft", "", "A ledger draft."),
        ),
        (
            "tribal/rule-v1.md",
            memory(
                "tribal",
                "Rule v1",
                "memory_is_latest: false\n",
                "The ledger closed weekly.",
            ),
        ),
        (
            "tribal/rule-v2.md",
            tribal("Rule v2", "", "The ledger closes weekly on Fridays."),
        ),
        (
            "tribal/later.md",
            memory(
                "tribal",
                "Later",
                "valid_from: 2026-07-01T00:00:00Z\n",
                "The ledger reopens in July.",
            ),
        ),
    ]);
    let listed = |extra: &[&str]| -> Vec<String> {
        let mut args = vec!["ledger", "--scope", "memory"];
        args.extend_from_slice(extra);
        let doc = ws.found(HASH, &args);
        let mut ids: Vec<String> = hits(&doc)
            .iter()
            .map(|hit| hit["id"].as_str().expect("id").to_string())
            .collect();
        ids.sort();
        ids
    };
    let id = |rel: &str| format!("mem:memory/{rel}");

    let plain = listed(&[]);
    assert!(plain.contains(&id("tribal/kept")), "{plain:?}");
    assert!(plain.contains(&id("raw/raw")), "{plain:?}");
    assert!(!plain.contains(&id("pending/draft")), "{plain:?}");
    assert!(!plain.contains(&id("tribal/rule-v1")), "{plain:?}");

    let tribal_only = ws.found(HASH, &["ledger", "--scope", "memory", "--tier", "tribal"]);
    assert!(!hits(&tribal_only).is_empty());
    for found in hits(&tribal_only) {
        assert_eq!(found["tier"], "tribal", "{found}");
    }
    assert!(listed(&["--tier", "pending"]).contains(&id("pending/draft")));

    let superseded = ws.search(
        HASH,
        &["ledger", "--scope", "memory", "--include-superseded"],
    );
    assert!(
        superseded
            .stdout
            .lines()
            .any(|line| line.contains("decision \"Rule v1\"") && line.ends_with(" [SUPERSEDED]")),
        "{}",
        superseded.stdout
    );
    for as_of in ["2026-06-15", "2026-06-15T12:00:00Z"] {
        let dated = listed(&["--as-of", as_of]);
        assert!(!dated.contains(&id("tribal/later")), "{as_of}: {dated:?}");
        assert!(dated.contains(&id("tribal/kept")), "{as_of}: {dated:?}");
    }
}

#[test]
fn memory_filters_outside_scope_memory_or_with_bad_values_exit_two() {
    let ws = Ws::new("mem-badfilters");
    ws.write("repo/mod.py", &functions(&["post_ledger"]));
    ws.build();
    let cases: [(&[&str], &str); 6] = [
        (
            &["--tier", "tribal"],
            "--tier applies to --scope memory only",
        ),
        (
            &["--scope", "code", "--as-of", "2026-06-01"],
            "--as-of applies to --scope memory only",
        ),
        (
            &["--scope", "docs", "--include-superseded"],
            "--include-superseded applies to --scope memory only",
        ),
        (
            &["--scope", "memory", "--tier", "gold"],
            "--tier must be one of raw, drafts, tribal, archived, pending, got gold",
        ),
        (
            &["--scope", "memory", "--as-of", "yesterday"],
            "--as-of must be an ISO-8601 date, got yesterday",
        ),
        (
            &["--scope", "memory", "--as-of", "2026-13-45"],
            "--as-of must be an ISO-8601 date, got 2026-13-45",
        ),
    ];
    for (extra, message) in cases {
        let mut args = vec!["ledger"];
        args.extend_from_slice(extra);
        let run = ws.search(HASH, &args);
        assert_eq!(run.code, Some(2), "{args:?}: {}", run.report());
        assert_eq!(run.stderr, format!("Error: {message}\n"), "{args:?}");
        assert!(run.stdout.is_empty(), "{args:?}: {}", run.report());
    }
}

#[test]
fn a_memory_votes_only_inside_the_top_max_fifty_or_limit() {
    let ws = Ws::new("mem-pool");
    let names_list: Vec<String> = (1..=70).map(|n| format!("widget_{n:02}")).collect();
    let refs: Vec<&str> = names_list.iter().map(String::as_str).collect();
    ws.write("repo/mod.py", &functions(&refs));
    ws.build();
    let rule = |tier: &str| {
        memory(
            tier,
            "Widget rule",
            "",
            "Every widget call goes through `widget_45` and `widget_55`.",
        )
    };
    let rank_of = |doc: &Value, name: &str| names(doc).iter().position(|found| found == name);

    ws.only_memories(&[("archived/rule.md", rule("archived"))]);
    let unvoted_all = ws.found(HASH, &["widget", "--scope", "code", "--limit", "70"]);
    assert_eq!(
        names(&unvoted_all),
        names_list,
        "equal matches keep line order"
    );
    let unvoted = ws.found(HASH, &["widget", "--scope", "code", "--limit", "60"]);

    ws.only_memories(&[("tribal/rule.md", rule("tribal"))]);
    let short = ws.found(HASH, &["widget", "--scope", "code"]);
    assert_eq!(hits(&short).len(), 20, "{short}");
    assert_eq!(
        hit(&short, "widget_45")["boosted_by"][0]["id"],
        "mem:memory/tribal/rule",
        "{short}"
    );
    assert_eq!(rank_of(&short, "widget_55"), None, "{short}");

    let wide = ws.found(HASH, &["widget", "--scope", "code", "--limit", "60"]);
    for name in ["widget_45", "widget_55"] {
        assert_eq!(
            hit(&wide, name)["boosted_by"][0]["id"],
            "mem:memory/tribal/rule",
            "{name}: {wide}"
        );
    }
    let lifted = rank_of(&wide, "widget_55").expect("widget_55 listed");
    let plain = rank_of(&unvoted, "widget_55").expect("widget_55 listed");
    assert!(lifted < plain, "widget_55 at {lifted}, unvoted at {plain}");
}
