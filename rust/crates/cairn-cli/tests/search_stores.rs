//! `cairn search --all-stores`: the code of every registered workspace store
//! as one attributed list, naming the stores that cannot be searched (FR-010).

mod common;

use std::path::{Path, PathBuf};

use cairn_query::tools_search::{HASH_MODEL, floats_to_blob, hash_vec};
use common::{Run, run_cairn};
use serde_json::{Value, json};

/// A temp home holding any number of workspaces, each built into its
/// home-default store so it is registered.
struct Home {
    dir: PathBuf,
}

impl Home {
    fn new(tag: &str) -> Home {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = cairn_store::paths::resolve_path(&std::env::temp_dir())
            .join(format!("cairn-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("home");
        Home { dir }
    }

    fn cairn(&self, cwd: &Path, args: &[&str]) -> Run {
        run_cairn(&self.dir, Some(cwd), &[] as &[(&str, &str)], args, None)
    }

    fn ok(&self, cwd: &Path, args: &[&str]) -> Run {
        let run = self.cairn(cwd, args);
        assert!(run.ok(), "{args:?}: {}", run.report());
        run
    }

    /// A registered workspace holding `word`'s functions, document and memory,
    /// with stored code vectors when `vectors`. Returns `(workspace, store)`.
    fn workspace(&self, name: &str, word: &str, vectors: bool) -> (String, PathBuf) {
        let source =
            format!("def {word}_post():\n    return 1\n\n\ndef {word}_{name}():\n    return 2\n");
        let (workspace, db) = self.registered(name, &source, word);
        if vectors {
            store_code_vectors(&db, &format!("{word} post"));
        }
        (workspace, db)
    }

    fn registered(&self, name: &str, source: &str, word: &str) -> (String, PathBuf) {
        let root = self.dir.join(name);
        std::fs::create_dir_all(root.join("repo/.git")).expect("repo marker");
        std::fs::write(root.join(format!("repo/{name}.py")), source).expect("source");
        std::fs::create_dir_all(root.join("docs")).expect("docs");
        std::fs::write(
            root.join("docs/guide.md"),
            format!("# Guide\n\n## Posting\n\nEvery {word} entry balances.\n"),
        )
        .expect("document");
        let root_text = root.to_str().expect("utf8 root").to_string();
        self.ok(&root, &["build", "--workspace", &root_text]);
        self.ok(&root, &["wiki", "import", "docs"]);
        let config: Value =
            serde_json::from_str(&self.ok(&root, &["config", "--json"]).stdout).expect("config");
        let memory = Path::new(config["knowledge"].as_str().expect("knowledge"))
            .join("memory/tribal/rule.md");
        std::fs::create_dir_all(memory.parent().expect("parent")).expect("memory dir");
        std::fs::write(
            &memory,
            format!(
                "---\ntype: tribal-decision\ntitle: Rule\nmemory_tier: tribal\nmemory_type: decision\n---\nThe {word} closes monthly.\n"
            ),
        )
        .expect("memory");
        (
            config["workspace"].as_str().expect("workspace").to_string(),
            PathBuf::from(config["db"].as_str().expect("db")),
        )
    }

    fn search(&self, args: &[&str]) -> Run {
        let mut all = vec!["search"];
        all.extend_from_slice(args);
        self.cairn(&self.dir, &all)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Give every symbol of `db` the hash vector of `text`.
fn store_code_vectors(db: &Path, text: &str) {
    let vector: Vec<f32> = hash_vec(text).into_iter().map(|x| x as f32).collect();
    let stored = rusqlite::Connection::open(db)
        .expect("store")
        .execute(
            "INSERT INTO embeddings (symbol_id, model, dim, vec, chunk) \
             SELECT id, ?1, ?2, ?3, name FROM symbols",
            rusqlite::params![HASH_MODEL, vector.len() as i64, floats_to_blob(&vector)],
        )
        .expect("code vectors");
    assert!(stored > 0, "no symbol in {}", db.display());
}

fn json_of(run: &Run) -> Value {
    serde_json::from_str(&run.stdout)
        .unwrap_or_else(|e| panic!("stdout is not one JSON document ({e}): {}", run.report()))
}

fn hits(doc: &Value) -> &Vec<Value> {
    doc["hits"].as_array().expect("hits list")
}

/// The `   workspace PATH` line of every hit block, in rank order; a block
/// without one shows as an empty string.
fn workspace_lines(stdout: &str) -> Vec<String> {
    let mut shown: Vec<String> = Vec::new();
    for line in stdout.lines() {
        let starts_hit = line
            .split_once(". [")
            .is_some_and(|(rank, _)| !rank.is_empty() && rank.chars().all(|c| c.is_ascii_digit()));
        if starts_hit {
            shown.push(String::new());
        } else if let (Some(path), Some(last)) =
            (line.strip_prefix("   workspace "), shown.last_mut())
        {
            *last = path.to_string();
        }
    }
    shown
}

/// Overwrite a store database with bytes SQLite cannot read.
fn corrupt(db: &Path) {
    std::fs::write(db, b"this is not a sqlite database at all, not even close").expect("corrupt");
    for sidecar in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{sidecar}", db.display()));
    }
}

#[test]
fn all_stores_merges_code_hits_and_names_each_workspace() {
    let home = Home::new("stores-merge");
    let (alpha, _) = home.workspace("alpha", "ledger", true);
    let (beta, _) = home.workspace("beta", "ledger", true);
    let args = ["ledger", "--all-stores", "--scope", "code"];

    let text = home.search(&args);
    assert_eq!(text.code, Some(0), "{}", text.report());
    let shown = workspace_lines(&text.stdout);
    assert!(!shown.is_empty(), "{}", text.stdout);
    assert!(
        shown.iter().all(|path| *path == alpha || *path == beta),
        "{}",
        text.stdout
    );
    assert!(
        shown.contains(&alpha) && shown.contains(&beta),
        "{}",
        text.stdout
    );

    let mut with_json = args.to_vec();
    with_json.push("--json");
    let run = home.search(&with_json);
    assert_eq!(run.code, Some(0), "{}", run.report());
    let doc = json_of(&run);
    let scores: Vec<f64> = hits(&doc)
        .iter()
        .map(|hit| hit["score"].as_f64().expect("score"))
        .collect();
    assert!(scores.windows(2).all(|pair| pair[0] >= pair[1]), "{doc}");
    let mut workspaces = std::collections::BTreeSet::new();
    for hit in hits(&doc) {
        assert_eq!(hit["layer"], "code", "{hit}");
        workspaces.insert(hit["workspace"].as_str().expect("workspace").to_string());
    }
    assert_eq!(
        workspaces.into_iter().collect::<Vec<_>>(),
        [alpha.clone(), beta.clone()]
    );
    let listed: Vec<String> = hits(&doc)
        .iter()
        .map(|hit| hit["workspace"].as_str().expect("workspace").to_string())
        .collect();
    assert_eq!(listed, shown);
    assert_eq!(doc["errors"], json!({}));
}

#[test]
fn all_stores_finds_several_words_in_each_store() {
    let home = Home::new("stores-words");
    let source = "def deleteArticle():\n    return 1\n";
    let (alpha, alpha_db) = home.registered("alpha", source, "ledger");
    let (beta, _) = home.registered("beta", source, "ledger");
    store_code_vectors(&alpha_db, "delete article");

    let run = home.search(&[
        "delete article",
        "--all-stores",
        "--scope",
        "code",
        "--json",
    ]);
    assert_eq!(run.code, Some(0), "{}", run.report());
    let doc = json_of(&run);
    let mut found: Vec<(&str, &str, &Value)> = hits(&doc)
        .iter()
        .map(|hit| {
            (
                hit["workspace"].as_str().expect("workspace"),
                hit["name"].as_str().expect("name"),
                &hit["via"],
            )
        })
        .collect();
    found.sort_by_key(|(workspace, ..)| *workspace);
    let keyword = json!(["keyword"]);
    assert_eq!(
        found,
        [
            (alpha.as_str(), "deleteArticle", &keyword),
            (beta.as_str(), "deleteArticle", &keyword),
        ],
        "{doc}"
    );
    assert_eq!(doc["errors"], json!({}));
}

#[test]
fn all_stores_outside_scope_code_exits_two() {
    let home = Home::new("stores-scope");
    home.workspace("alpha", "ledger", false);
    for scope in [None, Some("docs"), Some("memory"), Some("all")] {
        let mut args = vec!["ledger", "--all-stores"];
        if let Some(scope) = scope {
            args.extend(["--scope", scope]);
        }
        let run = home.search(&args);
        assert_eq!(run.code, Some(2), "{scope:?}: {}", run.report());
        assert_eq!(
            run.stderr, "Error: --all-stores searches code only; add --scope code\n",
            "{scope:?}"
        );
        assert!(run.stdout.is_empty(), "{scope:?}: {}", run.report());
    }
}

#[test]
fn an_unsearchable_store_is_named_while_the_others_answer() {
    let home = Home::new("stores-partial");
    let (alpha, _) = home.workspace("alpha", "ledger", true);
    let (beta, _) = home.workspace("beta", "ledger", false);
    let (gamma, gamma_db) = home.workspace("gamma", "ledger", false);
    corrupt(&gamma_db);
    let args = ["ledger", "--all-stores", "--scope", "code"];

    let text = home.search(&args);
    assert_eq!(text.code, Some(0), "{}", text.report());
    let prefix = format!("Note: store {gamma} not searched: ");
    assert!(
        text.stdout.lines().any(|line| line.starts_with(&prefix)
            && line.ends_with('.')
            && line.len() > prefix.len() + 1),
        "{}",
        text.stdout
    );

    let mut with_json = args.to_vec();
    with_json.push("--json");
    let run = home.search(&with_json);
    assert_eq!(run.code, Some(0), "{}", run.report());
    let doc = json_of(&run);
    let mut answered = std::collections::BTreeSet::new();
    for hit in hits(&doc) {
        let workspace = hit["workspace"].as_str().expect("workspace");
        answered.insert(workspace.to_string());
        if workspace == beta {
            assert_eq!(hit["via"], json!(["keyword"]), "{hit}");
        }
    }
    assert_eq!(answered.into_iter().collect::<Vec<_>>(), [alpha, beta]);
    let errors = doc["errors"].as_object().expect("errors object");
    assert_eq!(errors.keys().collect::<Vec<_>>(), [&gamma]);
    assert!(
        errors[&gamma]
            .as_str()
            .is_some_and(|reason| !reason.is_empty()),
        "{doc}"
    );
}

#[test]
fn no_registered_or_searchable_store_exits_one() {
    let empty = Home::new("stores-none");
    let run = empty.search(&["ledger", "--all-stores", "--scope", "code"]);
    assert_eq!(run.code, Some(1), "{}", run.report());
    assert_eq!(run.stderr, "Error: No stores are registered.\n");
    assert!(run.stdout.is_empty(), "{}", run.report());

    let broken = Home::new("stores-broken");
    let (_, alpha_db) = broken.workspace("alpha", "ledger", false);
    let (_, beta_db) = broken.workspace("beta", "ledger", false);
    corrupt(&alpha_db);
    corrupt(&beta_db);
    let run = broken.search(&["ledger", "--all-stores", "--scope", "code"]);
    assert_eq!(run.code, Some(1), "{}", run.report());
    assert_eq!(run.stderr, "Error: No store could be searched.\n");
    assert!(run.stdout.is_empty(), "{}", run.report());

    let unparseable = Home::new("stores-registry");
    let registry = unparseable.dir.join("workspaces.json");
    std::fs::write(&registry, "{ truncated").expect("registry");
    let run = unparseable.search(&["ledger", "--all-stores", "--scope", "code"]);
    assert_eq!(run.code, Some(1), "{}", run.report());
    let named = format!(
        "Error: {} is not a parseable workspace registry (",
        registry.display()
    );
    assert!(
        run.stderr.starts_with(&named) && run.stderr.ends_with(")\n"),
        "{}",
        run.report()
    );
    assert!(run.stdout.is_empty(), "{}", run.report());
}
