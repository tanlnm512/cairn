//! `cairn search` ranking: modes, scopes, the embedding fallbacks, one fused
//! list, prefixed ids and the per-layer hit shapes (FR-002 to FR-006).

mod common;

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use cairn_daemon::tools::{ToolCtx, dispatch};
use common::{FakeServer, Run, no_backend_env, run_cairn, unit};
use serde_json::{Value, json};

type Env = [(&'static str, String)];

const HASH: &Env = &[];

/// A temp home with a workspace: Python sources under `ws/repo`, documents
/// under `ws/docs`, the store at `ws/store.kg` and its default knowledge
/// bundle at `ws/.knowledge`.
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

    /// A knowledge-bundle file.
    fn note(&self, rel: &str, text: &str) {
        self.write(&format!(".knowledge/{rel}"), text);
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

    /// Build the store, then run `cairn embed` through `env`'s backend.
    fn index(&self, env: &Env) {
        self.build();
        self.ok(env, &["embed", "--db", &self.db]);
    }

    /// Import every document under `ws/docs`, embedding passages through `env`.
    fn import(&self, env: &Env) {
        let docs = self.root.join("docs");
        let docs = docs.to_str().expect("utf8 docs");
        self.ok(
            env,
            &[
                "wiki",
                "import",
                docs,
                "--db",
                &self.db,
                "--knowledge",
                &self.knowledge,
            ],
        );
    }

    fn embed_memories(&self, env: &Env) {
        self.ok(env, &["memory", "embed", "--db", &self.db]);
    }

    fn search(&self, env: &Env, args: &[&str]) -> Run {
        let mut all = vec!["search"];
        all.extend_from_slice(args);
        all.extend(["--db", &self.db]);
        self.cairn(env, &all)
    }

    /// The `--json` document of a search that must answer.
    fn found(&self, env: &Env, args: &[&str]) -> Value {
        let mut all = args.to_vec();
        all.push("--json");
        let run = self.search(env, &all);
        assert_eq!(run.code, Some(0), "{all:?}: {}", run.report());
        json(&run)
    }
}

impl Drop for Ws {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

fn json(run: &Run) -> Value {
    serde_json::from_str(&run.stdout)
        .unwrap_or_else(|e| panic!("stdout is not one JSON document ({e}): {}", run.report()))
}

fn hits(doc: &Value) -> &Vec<Value> {
    doc["hits"].as_array().expect("hits list")
}

/// `(name or id, score to 4 decimals, via lists)` of every hit, in rank order.
fn ranked(doc: &Value) -> Vec<(String, String, Vec<String>)> {
    hits(doc)
        .iter()
        .map(|hit| {
            let label = hit["name"].as_str().or(hit["id"].as_str()).expect("label");
            let via = hit["via"]
                .as_array()
                .expect("via")
                .iter()
                .map(|v| v.as_str().expect("list name").to_string())
                .collect();
            (
                label.to_string(),
                format!("{:.4}", hit["score"].as_f64().expect("score")),
                via,
            )
        })
        .collect()
}

fn names(doc: &Value) -> Vec<String> {
    hits(doc)
        .iter()
        .filter_map(|hit| hit["name"].as_str().map(str::to_string))
        .collect()
}

fn ids(doc: &Value) -> Vec<String> {
    hits(doc)
        .iter()
        .map(|hit| hit["id"].as_str().expect("id").to_string())
        .collect()
}

fn via(list: &[&str]) -> Vec<String> {
    list.iter().map(|name| name.to_string()).collect()
}

/// One Python function per name, each returning a constant.
fn functions(names: &[&str]) -> String {
    names
        .iter()
        .map(|name| format!("def {name}():\n    return 1\n\n\n"))
        .collect()
}

/// A unit vector at cosine `cos` from the query axis, its remainder on `axis`.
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

/// Build `ws` with one embedded memory about `ledger`.
fn ledger_memory(ws: &Ws) {
    ws.note(
        "memory/tribal/nightly.md",
        &memory("Nightly", "", "The ledger posts nightly."),
    );
    ws.build();
    ws.embed_memories(HASH);
}

fn memory(title: &str, extra: &str, body: &str) -> String {
    format!(
        "---\ntype: tribal-decision\ntitle: {title}\nmemory_tier: tribal\nmemory_type: decision\n{extra}---\n{body}\n"
    )
}

static ENV_LOCK: Mutex<()> = Mutex::new(());

/// Call an MCP tool in-process on the workspace's store and bundle, with the
/// harness env plus `env` pinned in this process for the call.
fn mcp(ws: &Ws, env: &Env, tool: &str, args: Value) -> Result<String, String> {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let home = ws.home.to_str().expect("utf8 home").to_string();
    let mut pinned: Vec<(&str, Option<String>)> = vec![
        ("HOME", Some(home.clone())),
        ("CAIRN_HOME", Some(home)),
        ("CAIRN_TELEMETRY", Some("off".into())),
        ("CAIRN_EMBED_BACKEND", Some("hash".into())),
        ("CAIRN_EMBED_BASE_URL", None),
        ("CAIRN_RERANK", Some("0".into())),
    ];
    for (key, value) in env {
        pinned.retain(|(pinned_key, _)| pinned_key != key);
        pinned.push((key, Some(value.clone())));
    }
    let saved: Vec<(&str, Option<std::ffi::OsString>)> = pinned
        .iter()
        .map(|(key, _)| (*key, std::env::var_os(key)))
        .collect();
    let apply = |vars: &[(&str, Option<std::ffi::OsString>)]| {
        for (key, value) in vars {
            // SAFETY: every env change in this test binary holds ENV_LOCK.
            unsafe {
                match value {
                    Some(value) => std::env::set_var(key, value),
                    None => std::env::remove_var(key),
                }
            }
        }
    };
    let wanted: Vec<(&str, Option<std::ffi::OsString>)> = pinned
        .iter()
        .map(|(key, value)| (*key, value.as_ref().map(Into::into)))
        .collect();
    apply(&wanted);
    let ctx = ToolCtx::new(Path::new(&ws.db), &ws.root, Path::new(&ws.knowledge), false);
    let result = dispatch(&ctx, tool, &args).map_err(|failure| failure.0);
    apply(&saved);
    result
}

#[test]
fn keyword_mode_ranks_by_keyword_alone_and_ignores_the_threshold() {
    let ws = Ws::new("rank-keyword");
    ws.write(
        "repo/mod.py",
        &functions(&[
            "parse_order",
            "parse_invoice",
            "render_order",
            "zap_handler",
        ]),
    );
    ws.build();

    let args = ["parse_*", "--mode", "keyword", "--scope", "code"];
    let first = ws.search(HASH, &args);
    assert_eq!(first.code, Some(0), "{}", first.report());
    let strict = ws.search(HASH, &[&args[..], &["--threshold", "1.0"]].concat());
    assert_eq!(first.stdout, strict.stdout);

    let doc = ws.found(HASH, &args);
    let mut found = names(&doc);
    found.sort();
    assert_eq!(found, ["parse_invoice", "parse_order"], "{doc}");
    for (_, _, lists) in ranked(&doc) {
        assert_eq!(lists, via(&["keyword"]), "{doc}");
    }
    assert_eq!(doc["backend"], Value::Null);
}

#[test]
fn semantic_mode_ranks_by_vectors_alone_and_applies_the_threshold() {
    let server = stand_in(
        "refund money",
        &[
            ("Credit is issued", 0.9, 2),
            ("Audit trail kept", 0.25, 3),
            ("Refund money here", 0.0, 4),
        ],
    );
    let env = server.env();
    let ws = Ws::new("rank-semantic");
    ws.write("repo/mod.py", &functions(&["refund_money"]));
    ws.write(
        "docs/credit.md",
        "# Credit\n\n## Rule\n\nCredit is issued.\n",
    );
    ws.write("docs/audit.md", "# Audit\n\n## Rule\n\nAudit trail kept.\n");
    ws.write(
        "docs/refund.md",
        "# Other\n\n## Rule\n\nRefund money here.\n",
    );
    ws.build();
    ws.import(&env);
    let base = ["refund money", "--mode", "semantic", "--scope", "docs"];

    let credit = "doc:wiki/documents/credit#0";
    let default = ws.found(&env, &base);
    assert_eq!(ids(&default), [credit], "{default}");
    assert_eq!(ranked(&default)[0].2, via(&["vector"]));
    let loose = ws.found(&env, &[&base[..], &["--threshold", "0.2"]].concat());
    assert_eq!(
        ids(&loose),
        [credit, "doc:wiki/documents/audit#0"],
        "{loose}"
    );
}

#[test]
fn hybrid_mode_fuses_keyword_and_vector_rankings_with_k_sixty() {
    let server = stand_in(
        "ledger",
        &[
            ("Move funds", 1.0, 2),
            ("posts into", 0.8, 3),
            ("Lock the", 0.0, 4),
        ],
    );
    let env = server.env();
    let ws = Ws::new("rank-hybrid");
    ws.write("repo/mod.py", &functions(&["post_entry"]));
    ws.note(
        "memory/tribal/post.md",
        &memory("Post", "", "The ledger posts into the ledger."),
    );
    ws.note(
        "memory/tribal/lock.md",
        &memory("Lock", "", "Lock the ledger nightly."),
    );
    ws.note(
        "memory/tribal/transfer.md",
        &memory("Transfer", "", "Move funds between accounts."),
    );
    ws.build();
    ws.embed_memories(&env);

    let doc = ws.found(&env, &["ledger", "--scope", "memory"]);
    assert_eq!(
        ranked(&doc),
        [
            (
                "mem:memory/tribal/post".to_string(),
                "0.0325".to_string(),
                via(&["keyword", "vector"])
            ),
            (
                "mem:memory/tribal/transfer".to_string(),
                "0.0164".to_string(),
                via(&["vector"])
            ),
            (
                "mem:memory/tribal/lock".to_string(),
                "0.0161".to_string(),
                via(&["keyword"])
            ),
        ],
        "{doc}"
    );
}

#[test]
fn a_limit_above_fifty_widens_each_ranking() {
    let ws = Ws::new("rank-widen");
    let names: Vec<String> = (0..120).map(|n| format!("widget_{n:03}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    ws.write("repo/mod.py", &functions(&names));
    ws.index(HASH);
    for mode in ["keyword", "hybrid"] {
        let doc = ws.found(
            HASH,
            &[
                "widget", "--mode", mode, "--scope", "code", "--limit", "100",
            ],
        );
        assert_eq!(hits(&doc).len(), 100, "{mode}");
    }
}

#[test]
fn memories_keep_their_own_cutoff_whatever_the_threshold() {
    let server = stand_in("quokka harbor", &[("pelican", 0.2, 3), ("walrus", 0.05, 4)]);
    let env = server.env();
    let ws = Ws::new("rank-memcut");
    ws.write("repo/mod.py", &functions(&["dock_ops"]));
    ws.note(
        "memory/tribal/pelican.md",
        &memory("Pier birds", "", "The pelican nests by the pier."),
    );
    ws.note(
        "memory/tribal/walrus.md",
        &memory("Beach animals", "", "The walrus sleeps on the beach."),
    );
    ws.index(&env);
    ws.embed_memories(&env);
    let base = ["quokka harbor", "--mode", "semantic"];

    let strict = ws.found(&env, &[&base[..], &["--threshold", "0.5"]].concat());
    assert_eq!(ids(&strict), ["mem:memory/tribal/pelican"], "{strict}");
    let open = ws.found(&env, &[&base[..], &["--threshold", "0"]].concat());
    let found = ids(&open);
    assert!(
        found.contains(&"mem:memory/tribal/pelican".to_string()),
        "{open}"
    );
    assert!(names(&open).is_empty(), "no code hit: {open}");
    assert!(
        !found.contains(&"mem:memory/tribal/walrus".to_string()),
        "{open}"
    );
}

/// A function, an imported passage, a knowledge document, a wiki page, a
/// compass guide and a tribal memory, each holding `ledger`.
fn every_store(ws: &Ws) {
    ws.write("repo/mod.py", &functions(&["post_ledger"]));
    ws.write(
        "docs/guide.md",
        "# Guide\n\n## Posting\n\nEvery ledger entry balances.\n",
    );
    ws.note(
        "knowledge/decision/policy.md",
        "---\ntype: Decision\ntitle: Ledger policy\n---\nClose the ledger monthly.\n",
    );
    ws.note(
        "wiki/pages/overview.md",
        "---\ntype: Wiki\ntitle: Ledger overview\n---\nThe ledger module.\n",
    );
    ws.note(
        "compass/ledger.md",
        "---\ntype: Compass\ntitle: Ledger compass\n---\nStart at the ledger.\n",
    );
    ws.note(
        "memory/tribal/rule.md",
        &memory(
            "Ledger rule",
            "memory_stance: preferred\n",
            "Post through `post_ledger`.",
        ),
    );
}

#[test]
fn each_scope_searches_its_layers_and_no_other() {
    let ws = Ws::new("rank-scopes");
    every_store(&ws);
    ws.build();
    ws.import(HASH);
    let scoped = |scope: &str| {
        let mut found = ids(&ws.found(HASH, &["ledger", "--scope", scope]));
        found.sort();
        found
    };

    let code = ws.found(HASH, &["ledger", "--scope", "code"]);
    assert_eq!(names(&code), ["post_ledger"], "{code}");
    assert_eq!(hits(&code).len(), 1, "{code}");
    let docs = scoped("docs");
    assert_eq!(
        docs,
        [
            "doc:wiki/documents/guide#0",
            "know:knowledge/decision/policy",
            "wiki:compass/ledger",
            "wiki:wiki/pages/overview",
        ]
    );
    assert_eq!(scoped("memory"), ["mem:memory/tribal/rule"]);
    let mut all = docs.clone();
    all.extend(scoped("memory"));
    all.extend(ids(&code));
    all.sort();
    assert_eq!(scoped("all"), all);
}

#[test]
fn generated_pages_rank_by_keyword_and_are_skipped_in_semantic_mode() {
    let ws = Ws::new("rank-pages");
    ws.write("repo/mod.py", &functions(&["reconciliation_ledger"]));
    ws.write(
        "docs/close.md",
        "# Close\n\n## Steps\n\nreconciliation ledger\n",
    );
    ws.note(
        "wiki/pages/recon.md",
        "---\ntype: Wiki\ntitle: Month end\n---\nThe ledger closes each month.\n\nA reconciliation runs after it.\n",
    );
    ws.index(HASH);
    ws.import(HASH);
    let query = "reconciliation ledger";
    let note = "Note: generated pages have no vectors and were not searched in semantic mode.";
    let page = "wiki:wiki/pages/recon";

    for mode in ["hybrid", "keyword"] {
        let doc = ws.found(HASH, &[query, "--scope", "docs", "--mode", mode]);
        let hit = hits(&doc)
            .iter()
            .find(|hit| hit["id"] == page)
            .unwrap_or_else(|| panic!("{mode}: page missing: {doc}"));
        assert_eq!(hit["via"], json!(["keyword"]), "{mode}");
    }
    for scope in ["docs", "all"] {
        let run = ws.search(HASH, &[query, "--scope", scope, "--mode", "semantic"]);
        assert_eq!(run.code, Some(0), "{scope}: {}", run.report());
        assert!(!run.stdout.contains(page), "{scope}: {}", run.stdout);
        assert!(
            run.stdout.lines().any(|line| line == note),
            "{scope}: {}",
            run.stdout
        );
    }
    let code = ws.search(HASH, &[query, "--scope", "code", "--mode", "semantic"]);
    assert_eq!(code.code, Some(2), "{}", code.report());
}

#[test]
fn hybrid_falls_back_to_keyword_when_the_query_cannot_be_embedded() {
    let ws = Ws::new("rank-fallback");
    ws.write("repo/mod.py", &functions(&["post_ledger", "ledger_close"]));
    ledger_memory(&ws);
    let env: Vec<(&'static str, String)> = no_backend_env()
        .into_iter()
        .map(|(key, value)| (key, value.to_string()))
        .collect();
    let prefix = "vector ranking unavailable (backend server: ";
    let suffix = "); results are keyword only.";

    let text = ws.search(&env, &["ledger"]);
    assert_eq!(text.code, Some(0), "{}", text.report());
    let note = text
        .stdout
        .lines()
        .find_map(|line| line.strip_prefix("Note: "))
        .filter(|note| note.starts_with(prefix) && note.ends_with(suffix))
        .unwrap_or_else(|| panic!("fallback note missing: {}", text.stdout));
    assert!(
        note.len() > prefix.len() + suffix.len(),
        "no reason: {note}"
    );

    let doc = ws.found(&env, &["ledger"]);
    assert!(!hits(&doc).is_empty(), "{doc}");
    for (label, _, lists) in ranked(&doc) {
        assert_eq!(lists, via(&["keyword"]), "{label}");
    }
    assert!(
        doc["notes"]
            .as_array()
            .expect("notes")
            .contains(&json!(note)),
        "{doc}"
    );

    let code = ws.found(&env, &["ledger", "--scope", "code"]);
    assert_eq!(code["notes"], json!([]), "{code}");
    assert_eq!(code["backend"], Value::Null, "{code}");
}

#[test]
fn semantic_mode_fails_when_the_query_cannot_be_embedded() {
    let unreachable: Vec<(&'static str, String)> = no_backend_env()
        .into_iter()
        .map(|(key, value)| (key, value.to_string()))
        .collect();
    let first = Ws::new("rank-semfail-down");
    first.write("repo/mod.py", &functions(&["post_ledger"]));
    ledger_memory(&first);
    let server = FakeServer::spawn();
    let other_model = server.env();
    let second = Ws::new("rank-semfail-model");
    second.write("repo/mod.py", &functions(&["post_ledger"]));
    ledger_memory(&second);

    let head = "semantic mode needs query vectors: backend server: ";
    let tail = "; use --mode hybrid or keyword, or run cairn doctor";
    for (ws, env) in [(&first, &unreachable), (&second, &other_model)] {
        let run = ws.search(env, &["ledger", "--mode", "semantic"]);
        assert_eq!(run.code, Some(1), "{}", run.report());
        assert!(run.stdout.is_empty(), "{}", run.report());
        let message = run
            .stderr
            .strip_prefix("Error: ")
            .and_then(|rest| rest.strip_suffix('\n'))
            .filter(|message| message.starts_with(head) && message.ends_with(tail))
            .unwrap_or_else(|| panic!("{}", run.report()));
        assert!(
            message.len() > head.len() + tail.len(),
            "no reason: {message}"
        );

        let over_mcp = mcp(
            ws,
            env,
            "search",
            json!({"query": "ledger", "mode": "semantic"}),
        );
        assert_eq!(
            over_mcp,
            Err(message.replace("--mode hybrid", "mode=hybrid")),
            "MCP search"
        );
    }

    let fallback = second.search(&other_model, &["ledger"]);
    assert_eq!(fallback.code, Some(0), "{}", fallback.report());
    assert!(
        fallback
            .stdout
            .contains("Note: vector ranking unavailable (backend server: "),
        "{}",
        fallback.stdout
    );
    assert!(
        !fallback.stdout.contains("via vector"),
        "{}",
        fallback.stdout
    );
    assert!(!fallback.stdout.contains("+vector"), "{}", fallback.stdout);
}

#[test]
fn hash_backend_results_carry_the_token_overlap_note() {
    let ws = Ws::new("rank-hashnote");
    ws.write("repo/mod.py", &functions(&["post_ledger"]));
    ledger_memory(&ws);
    let note = "the hash embedder's vectors reflect token overlap only; configure an embedding \
                backend for meaning search (see cairn doctor).";
    for (scope, mode, noted) in [
        ("memory", "semantic", true),
        ("memory", "hybrid", true),
        ("memory", "keyword", false),
        ("all", "hybrid", true),
        ("code", "hybrid", false),
        ("code", "keyword", false),
    ] {
        let args = ["ledger", "--scope", scope, "--mode", mode];
        let text = ws.search(HASH, &args);
        assert_eq!(text.code, Some(0), "{scope} {mode}: {}", text.report());
        assert_eq!(
            text.stdout
                .lines()
                .any(|line| line == format!("Note: {note}")),
            noted,
            "{scope} {mode}: {}",
            text.stdout
        );
        let doc = ws.found(HASH, &args);
        let listed = doc["notes"]
            .as_array()
            .expect("notes")
            .contains(&json!(note));
        assert_eq!(listed, noted, "{scope} {mode}: {doc}");
        let backend = if noted { json!("hash") } else { Value::Null };
        assert_eq!(doc["backend"], backend, "{scope} {mode}");
    }
}

#[test]
fn hits_from_every_layer_form_one_list_capped_by_the_limit() {
    let server = stand_in(
        "quillon",
        &[("quillon guard", 0.95, 2), ("Sabre lore", 0.9, 5)],
    );
    let env = server.env();
    let ws = Ws::new("rank-onelist");
    ws.write("repo/mod.py", &functions(&["quillon_make", "blade_forge"]));
    ws.write(
        "docs/guard.md",
        "# Guard\n\n## Parts\n\nThe quillon guard.\n",
    );
    ws.note(
        "memory/tribal/sabre.md",
        &memory("Sabre", "", "Sabre lore."),
    );
    ws.index(&env);
    ws.import(&env);
    ws.embed_memories(&env);

    let doc = ws.found(&env, &["quillon"]);
    let ranks: Vec<u64> = hits(&doc)
        .iter()
        .map(|hit| hit["rank"].as_u64().expect("rank"))
        .collect();
    assert_eq!(ranks, (1..=ranks.len() as u64).collect::<Vec<_>>());
    let scores: Vec<f64> = hits(&doc)
        .iter()
        .map(|hit| hit["score"].as_f64().expect("score"))
        .collect();
    assert!(scores.windows(2).all(|pair| pair[0] >= pair[1]), "{doc}");
    let ranked = ranked(&doc);
    let entry = |label: &str| {
        ranked
            .iter()
            .position(|(found, _, _)| found.starts_with(label))
            .map(|at| (at, ranked[at].1.as_str(), ranked[at].2.clone()))
            .unwrap_or_else(|| panic!("{label} missing: {doc}"))
    };
    let passage = entry("doc:wiki/documents/guard#");
    let function = entry("quillon_make");
    let sabre = entry("mem:memory/tribal/sabre");
    assert_eq!(passage.1, "0.0328", "{doc}");
    assert_eq!(passage.2, via(&["keyword", "vector"]), "{doc}");
    assert_eq!(function.1, "0.0164", "{doc}");
    assert_eq!(function.2, via(&["keyword"]), "{doc}");
    assert_eq!(sabre.1, "0.0164", "{doc}");
    assert_eq!(sabre.2, via(&["vector"]), "{doc}");
    assert!(passage.0 < sabre.0 && sabre.0 < function.0, "{doc}");

    let capped = ws.found(&env, &["quillon", "--limit", "2"]);
    assert_eq!(hits(&capped).len(), 2, "{capped}");
    assert!(
        ids(&capped)[0].starts_with("doc:wiki/documents/guard#"),
        "{capped}"
    );
    assert_eq!(ids(&capped)[1], "mem:memory/tribal/sabre", "{capped}");
}

#[test]
fn ties_break_by_id_in_ascending_byte_order() {
    let ws = Ws::new("rank-ties");
    ws.write("repo/mod.py", &functions(&["make_quillon"]));
    ws.write("docs/guard.md", "# Guard\n\n## Parts\n\nThe quillon.\n");
    ws.note(
        "memory/tribal/hilt.md",
        &memory("Hilt", "", "The quillon rule."),
    );
    ws.build();
    ws.import(HASH);
    let expected = ws.found(HASH, &["quillon", "--mode", "keyword"]);
    let order = ids(&expected);
    assert_eq!(order.len(), 3, "{expected}");
    assert!(order[0].starts_with("doc:"), "{expected}");
    assert_eq!(order[1], "mem:memory/tribal/hilt", "{expected}");
    assert!(order[2].starts_with("sym:"), "{expected}");
    let scores: Vec<String> = ranked(&expected).into_iter().map(|(_, s, _)| s).collect();
    assert!(scores.iter().all(|score| *score == scores[0]), "{expected}");
    for _ in 0..4 {
        let again = ws.found(HASH, &["quillon", "--mode", "keyword"]);
        assert_eq!(ids(&again), order);
    }
}

#[test]
fn the_same_search_gives_the_same_list_on_every_run() {
    let ws = Ws::new("rank-stable");
    every_store(&ws);
    ws.index(HASH);
    ws.import(HASH);
    ws.embed_memories(HASH);
    for mode in ["hybrid", "semantic", "keyword"] {
        for json_flag in [None, Some("--json")] {
            let mut args = vec!["ledger", "--mode", mode];
            args.extend(json_flag);
            let first = ws.search(HASH, &args);
            assert_eq!(first.code, Some(0), "{args:?}: {}", first.report());
            for _ in 0..4 {
                let again = ws.search(HASH, &args);
                assert_eq!(again.stdout, first.stdout, "{args:?}");
            }
        }
    }
}

#[test]
fn every_hit_names_its_layer_and_a_prefixed_id() {
    let ws = Ws::new("rank-ids");
    every_store(&ws);
    ws.index(HASH);
    ws.import(HASH);
    let run = ws.search(HASH, &["ledger"]);
    assert_eq!(run.code, Some(0), "{}", run.report());
    let first = regex::Regex::new(r"^(\d+)\. \[(code|docs|memory)\] \S.*  \S.*$").expect("re");
    let second =
        regex::Regex::new(r"^   id (\S+) · score \d\.\d{4} · via [a-z]+(\+[a-z]+)*$").expect("re");
    let lines: Vec<&str> = run.stdout.lines().collect();
    let mut shown: Vec<(String, String)> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if let Some(head) = first.captures(line) {
            assert_eq!(head[1].parse::<usize>().expect("rank"), shown.len() + 1);
            let id_line = second
                .captures(lines[index + 1])
                .unwrap_or_else(|| panic!("bad id line: {}", lines[index + 1]));
            shown.push((head[2].to_string(), id_line[1].to_string()));
        }
    }
    assert!(!shown.is_empty(), "{}", run.stdout);
    let prefixed = |layer: &str, prefix: &str| {
        shown
            .iter()
            .any(|(shown_layer, id)| shown_layer == layer && id.starts_with(prefix))
    };
    assert!(prefixed("code", "sym:"), "{}", run.stdout);
    assert!(
        prefixed("docs", "doc:wiki/documents/guide#0"),
        "{}",
        run.stdout
    );
    assert!(
        prefixed("docs", "wiki:wiki/pages/overview"),
        "{}",
        run.stdout
    );
    assert!(
        prefixed("docs", "know:knowledge/decision/policy"),
        "{}",
        run.stdout
    );
    assert!(
        prefixed("memory", "mem:memory/tribal/rule"),
        "{}",
        run.stdout
    );

    let doc = ws.found(HASH, &["ledger"]);
    let listed: Vec<(String, String)> = hits(&doc)
        .iter()
        .map(|hit| {
            (
                hit["layer"].as_str().expect("layer").to_string(),
                hit["id"].as_str().expect("id").to_string(),
            )
        })
        .collect();
    assert_eq!(listed, shown);
}

#[test]
fn an_unchanged_item_keeps_its_id_across_runs_and_reindexing() {
    let ws = Ws::new("rank-stableids");
    every_store(&ws);
    ws.index(HASH);
    ws.import(HASH);
    let titled = |doc: &Value| -> Vec<(String, String)> {
        hits(doc)
            .iter()
            .map(|hit| {
                (
                    hit["title"].as_str().expect("title").to_string(),
                    hit["id"].as_str().expect("id").to_string(),
                )
            })
            .collect()
    };
    let before = titled(&ws.found(HASH, &["ledger", "--mode", "keyword"]));
    assert_eq!(
        titled(&ws.found(HASH, &["ledger", "--mode", "keyword"])),
        before
    );

    ws.write("repo/extra.py", &functions(&["unrelated_helper"]));
    let extra = ws.root.join("repo/extra.py");
    let root = ws.root.to_str().expect("utf8 root").to_string();
    ws.ok(
        HASH,
        &[
            "update",
            "--file",
            extra.to_str().expect("utf8 file"),
            "--workspace",
            &root,
            "--db",
            &ws.db,
        ],
    );
    ws.write(
        "docs/second.md",
        "# Second\n\n## More\n\nAnother ledger page.\n",
    );
    ws.import(HASH);
    ws.note(
        "memory/tribal/later.md",
        &memory("Later ledger rule", "", "The ledger reopens in spring."),
    );

    let after = titled(&ws.found(HASH, &["ledger", "--mode", "keyword", "--limit", "100"]));
    for (title, id) in &before {
        assert!(
            after.contains(&(title.clone(), id.clone())),
            "{title} lost id {id}: {after:?}"
        );
    }
}

#[test]
fn passage_hit_names_the_page_and_heading_path_wiki_read_opens() {
    let ws = Ws::new("rank-passage");
    ws.write("repo/mod.py", &functions(&["post_ledger"]));
    ws.build();
    let long = "abcdefg ".repeat(60);
    ws.write(
        "docs/handbook.md",
        &format!("# Handbook\n\n## Billing\n\n### Refunds\n\nrefundword {long}\n"),
    );
    ws.import(HASH);

    let run = ws.search(HASH, &["refundword"]);
    assert_eq!(run.code, Some(0), "{}", run.report());
    let lines: Vec<&str> = run.stdout.lines().collect();
    let at = lines
        .iter()
        .position(|line| {
            line.ends_with("[docs] Handbook › Billing > Refunds  page wiki/documents/handbook")
        })
        .unwrap_or_else(|| panic!("passage line missing: {}", run.stdout));
    let excerpt = lines[at + 1..]
        .iter()
        .find_map(|line| line.strip_prefix("   > "))
        .expect("excerpt line");
    assert!(excerpt.starts_with("refundword"), "{excerpt}");
    assert!(excerpt.chars().count() <= 200, "{excerpt}");

    let doc = ws.found(HASH, &["refundword"]);
    let hit = hits(&doc)
        .iter()
        .find(|hit| hit["layer"] == "docs")
        .expect("docs hit");
    assert_eq!(hit["source"], "passage");
    assert_eq!(hit["page_id"], "wiki/documents/handbook");
    assert_eq!(hit["heading_path"], "Billing > Refunds");

    let section = mcp(
        &ws,
        HASH,
        "wiki_read",
        json!({"page": hit["page_id"], "section": hit["heading_path"]}),
    )
    .expect("wiki_read answers");
    assert!(
        section.contains(&format!("refundword {}", long.trim_end())),
        "{section}"
    );
}

#[test]
fn memory_hit_shows_tier_stance_references_and_marks() {
    let ws = Ws::new("rank-memshape");
    ws.write("repo/mod.py", &functions(&["post_ledger"]));
    ws.build();
    ws.note(
        "memory/tribal/preferred.md",
        &memory(
            "Ledger preferred",
            "memory_stance: preferred\n",
            "Post the ledger through `post_ledger`.",
        ),
    );
    ws.note(
        "memory/tribal/tentative.md",
        &memory(
            "Ledger tentative",
            "memory_stance: tentative\n",
            "Post the ledger through `post_ledger` and `gone_ledger`.",
        ),
    );
    ws.note(
        "memory/tribal/plain.md",
        &memory(
            "Ledger plain",
            "",
            "The ledger posts through `post_ledger`.",
        ),
    );
    ws.note(
        "memory/tribal/stale.md",
        &memory("Ledger stale", "", "The ledger used `vanished_ledger`."),
    );
    let located = |extra: &[&str]| -> Vec<(String, String)> {
        let mut args = vec!["ledger", "--scope", "memory"];
        args.extend_from_slice(extra);
        let run = ws.search(HASH, &args);
        assert_eq!(run.code, Some(0), "{}", run.report());
        let mut found: Vec<(String, String)> = run
            .stdout
            .lines()
            .filter_map(|line| line.split_once(". [memory] decision \""))
            .filter_map(|(_, rest)| rest.split_once("\"  "))
            .map(|(title, location)| (title.to_string(), location.to_string()))
            .collect();
        found.sort();
        found
    };
    let shown = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(title, location)| (title.to_string(), location.to_string()))
            .collect()
    };

    assert_eq!(
        located(&[]),
        shown(&[
            ("Ledger plain", "(tribal, refs-verified=1.0)"),
            (
                "Ledger preferred",
                "(tribal, refs-verified=1.0, stance=preferred)"
            ),
            ("Ledger stale", "(tribal, refs-verified=0.0) [STALE]"),
            (
                "Ledger tentative",
                "(tribal, refs-verified=0.5, stance=tentative) [STALE]"
            ),
        ])
    );

    ws.note(
        "memory/tribal/plain.md",
        &memory(
            "Ledger plain",
            "memory_is_latest: false\n",
            "The ledger posts through `post_ledger`.",
        ),
    );
    ws.note(
        "memory/tribal/plain-v2.md",
        &memory(
            "Ledger plain v2",
            "",
            "The ledger posts through `post_ledger` only.",
        ),
    );
    let revised = located(&["--include-superseded"]);
    assert!(
        revised.contains(&(
            "Ledger plain".to_string(),
            "(tribal, refs-verified=1.0) [SUPERSEDED]".to_string()
        )),
        "{revised:?}"
    );

    let doc = ws.found(HASH, &["ledger", "--scope", "memory"]);
    let preferred = hits(&doc)
        .iter()
        .find(|hit| hit["id"] == "mem:memory/tribal/preferred")
        .expect("preferred memory");
    assert_eq!(preferred["tier"], "tribal");
    assert_eq!(preferred["stance"], "preferred");
    assert_eq!(preferred["refs_verified"], json!(1.0));
    assert_eq!(preferred["superseded"], json!(false));
}

fn keys(value: &Value) -> Vec<&str> {
    value
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect()
}

#[test]
fn json_document_holds_the_documented_keys_in_order() {
    let ws = Ws::new("rank-keys");
    let root = ws.root.to_str().expect("utf8 root").to_string();
    ws.write(
        "repo/mod.py",
        "def post_ledger():\n    ledger_helper()\n\n\ndef ledger_helper():\n    return 1\n",
    );
    ws.ok(HASH, &["build", "--workspace", &root]);
    ws.write(
        "docs/guide.md",
        "# Guide\n\n## Posting\n\nEvery ledger entry balances.\n",
    );
    ws.ok(HASH, &["wiki", "import", "docs"]);
    let config = json(&ws.ok(HASH, &["config", "--json"]));
    let bundle = PathBuf::from(config["knowledge"].as_str().expect("knowledge"));
    for (rel, text) in [
        (
            "knowledge/decision/policy.md",
            "---\ntype: Decision\ntitle: Ledger policy\n---\nClose the ledger monthly.\n"
                .to_string(),
        ),
        (
            "wiki/pages/overview.md",
            "---\ntype: Wiki\ntitle: Ledger overview\n---\nThe ledger module.\n".to_string(),
        ),
        (
            "memory/tribal/rule.md",
            memory("Ledger rule", "", "Post through `post_ledger`."),
        ),
    ] {
        let path = bundle.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(path, text).expect("write");
    }
    let document = |args: &[&str]| {
        let mut all = vec!["search", "ledger", "--json"];
        all.extend_from_slice(args);
        let run = ws.cairn(HASH, &all);
        assert_eq!(run.code, Some(0), "{args:?}: {}", run.report());
        json(&run)
    };
    let top = [
        "query", "scope", "mode", "backend", "cached", "hits", "notes",
    ];
    let opening = [
        "rank",
        "layer",
        "id",
        "title",
        "location",
        "score",
        "via",
        "boosted_by",
        "excerpt",
    ];
    let code_keys = [
        "kind",
        "name",
        "qualified_name",
        "file_path",
        "line",
        "repo",
    ];
    let with = |extra: &[&str]| -> Vec<String> {
        opening
            .iter()
            .chain(extra)
            .map(|key| key.to_string())
            .collect()
    };
    let hit_keys =
        |hit: &Value| -> Vec<String> { keys(hit).into_iter().map(str::to_string).collect() };

    let all = document(&[]);
    assert_eq!(keys(&all), top);
    let mut sources = std::collections::BTreeSet::new();
    for hit in hits(&all) {
        let expected = match (hit["layer"].as_str(), hit["source"].as_str()) {
            (Some("code"), _) => with(&code_keys),
            (Some("docs"), Some("passage")) => with(&["source", "page_id", "heading_path"]),
            (Some("docs"), _) => with(&["source"]),
            (Some("memory"), _) => with(&["tier", "stance", "refs_verified", "superseded"]),
            other => panic!("unknown layer {other:?}"),
        };
        sources.insert(format!(
            "{}:{}",
            hit["layer"].as_str().unwrap_or_default(),
            hit["source"].as_str().unwrap_or_default()
        ));
        assert_eq!(hit_keys(hit), expected, "{hit}");
    }
    assert_eq!(
        sources.into_iter().collect::<Vec<_>>(),
        [
            "code:",
            "docs:knowledge",
            "docs:page",
            "docs:passage",
            "memory:"
        ],
        "{all}"
    );

    let callers = document(&["--scope", "code", "--include-callers"]);
    assert_eq!(keys(&callers), top);
    let mut expected = code_keys.to_vec();
    expected.extend(["callers", "callees"]);
    for hit in hits(&callers) {
        assert_eq!(hit_keys(hit), with(&expected), "{hit}");
    }

    let stores = document(&["--scope", "code", "--all-stores"]);
    let mut top_with_errors = top.to_vec();
    top_with_errors.push("errors");
    assert_eq!(keys(&stores), top_with_errors);
    let mut expected = code_keys.to_vec();
    expected.push("workspace");
    for hit in hits(&stores) {
        assert_eq!(hit_keys(hit), with(&expected), "{hit}");
    }
}
