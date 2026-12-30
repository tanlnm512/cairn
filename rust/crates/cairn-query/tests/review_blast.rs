// F2
//! Regression tests for diff-seeded blast radius.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use cairn_query::blast::{BlastResult, BlastSeed, RadiusRow, compute_blast, render_blast};
use rusqlite::Connection;

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new(tag: &str) -> Self {
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "cairn-review-blast-{tag}-{}-{seq}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .status()
        .expect("git binary");
    assert!(status.success(), "git {args:?} failed");
}

fn init_repo(dir: &Path) {
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["config", "user.email", "test@example.com"]);
    git(dir, &["config", "user.name", "Test"]);
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn open_store(dir: &Path) -> Connection {
    cairn_store::schema::open_initialized(&dir.join("store.kg")).expect("store")
}

#[test]
fn pure_deletion_hunk_seeds_deleted_symbol_not_preceding_symbol() {
    let scratch = ScratchDir::new("pure-del");
    let root = scratch.path();
    init_repo(root);
    let baseline =
        "def alpha():\n    return 1\ndef beta():\n    return 2\ndef gamma():\n    return beta()\n";
    std::fs::write(root.join("a.py"), baseline).expect("write");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);

    let mut conn = open_store(root);
    let baseline_hash = sha256_hex(baseline.as_bytes());
    conn.execute(
        "INSERT INTO repos (id, name, path, language) VALUES ('r', 'r', '.', 'python')",
        [],
    )
    .expect("repo");
    conn.execute(
        "INSERT INTO files (id, repo_id, path, language, hash) VALUES ('f1', 'r', 'a.py', 'python', ?1)",
        rusqlite::params![baseline_hash],
    )
    .expect("file");
    conn.execute_batch(
        "INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end)
           VALUES ('s-alpha', 'f1', 'alpha', 'alpha', 'function', 1, 2),
                  ('s-beta', 'f1', 'beta', 'beta', 'function', 3, 4),
                  ('s-gamma', 'f1', 'gamma', 'gamma', 'function', 5, 6);
         INSERT INTO edges (id, source_id, target_id, target_name, kind, resolution)
           VALUES ('e1', 's-gamma', 's-beta', 'beta', 'call', 'exact');",
    )
    .expect("seed db");

    // Delete `beta` immediately after `alpha` so the new-side hunk line lands on `alpha`.
    let edited = "def alpha():\n    return 1\ndef gamma():\n    return beta()\n";
    std::fs::write(root.join("a.py"), edited).expect("edit");

    // Refresh removes the deleted symbol and nulls incoming edges, like incremental reindex.
    let mut refresh = |c: &mut Connection| -> Result<String, String> {
        c.execute_batch(
            "UPDATE edges SET target_id = NULL, resolution = 'unresolved' WHERE target_id = 's-beta';
             DELETE FROM symbols WHERE id = 's-beta';
             UPDATE symbols SET line_start = 3, line_end = 4 WHERE id = 's-gamma';",
        )
        .map_err(|e| e.to_string())?;
        Ok(String::new())
    };
    let result = compute_blast(
        &mut conn,
        &root.to_string_lossy(),
        None,
        false,
        500,
        &mut refresh,
    )
    .expect("blast");

    let seed_names: Vec<&str> = result.seeds.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(seed_names, vec!["beta"]);
    assert_eq!(result.radius.len(), 1);
    assert_eq!(result.radius[0].symbol, "gamma");
    assert_eq!(result.radius[0].depends_on, vec!["beta"]);
    assert_eq!(result.radius[0].resolution, "exact");
}

#[test]
fn pure_deletion_at_top_of_file_seeds_deleted_symbol() {
    let scratch = ScratchDir::new("top-del");
    let root = scratch.path();
    init_repo(root);
    let baseline = "def first():\n    return 1\n\ndef caller():\n    return first()\n";
    std::fs::write(root.join("a.py"), baseline).expect("write");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);

    let mut conn = open_store(root);
    let baseline_hash = sha256_hex(baseline.as_bytes());
    conn.execute(
        "INSERT INTO repos (id, name, path, language) VALUES ('r', 'r', '.', 'python')",
        [],
    )
    .expect("repo");
    conn.execute(
        "INSERT INTO files (id, repo_id, path, language, hash) VALUES ('f1', 'r', 'a.py', 'python', ?1)",
        rusqlite::params![baseline_hash],
    )
    .expect("file");
    conn.execute_batch(
        "INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end)
           VALUES ('s-first', 'f1', 'first', 'first', 'function', 1, 2),
                  ('s-caller', 'f1', 'caller', 'caller', 'function', 4, 5);
         INSERT INTO edges (id, source_id, target_id, target_name, kind, resolution)
           VALUES ('e1', 's-caller', 's-first', 'first', 'call', 'exact');",
    )
    .expect("seed db");

    std::fs::write(root.join("a.py"), "def caller():\n    return first()\n").expect("edit");

    let mut refresh = |c: &mut Connection| -> Result<String, String> {
        c.execute_batch(
            "UPDATE edges SET target_id = NULL, resolution = 'unresolved' WHERE target_id = 's-first';
             DELETE FROM symbols WHERE id = 's-first';
             UPDATE symbols SET line_start = 1, line_end = 2 WHERE id = 's-caller';",
        )
        .map_err(|e| e.to_string())?;
        Ok(String::new())
    };
    let result = compute_blast(
        &mut conn,
        &root.to_string_lossy(),
        None,
        false,
        500,
        &mut refresh,
    )
    .expect("blast");

    let seed_names: Vec<&str> = result.seeds.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(seed_names, vec!["first"]);
    assert_eq!(result.radius.len(), 1);
    assert_eq!(result.radius[0].symbol, "caller");
}

#[test]
fn non_utf8_git_diff_preserves_hunks_and_seeds() {
    let scratch = ScratchDir::new("latin1");
    let root = scratch.path();
    init_repo(root);
    let mut baseline =
        b"def mid():\n    # caf\xe9\n    return 1\n\ndef top():\n    return mid()\n".to_vec();
    std::fs::write(root.join("a.py"), &baseline).expect("write");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);

    let mut conn = open_store(root);
    conn.execute_batch(
        "INSERT INTO repos (id, name, path, language) VALUES ('r', 'r', '.', 'python');
         INSERT INTO files (id, repo_id, path, language) VALUES ('f1', 'r', 'a.py', 'python');
         INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end)
           VALUES ('s-mid', 'f1', 'mid', 'mid', 'function', 1, 3),
                  ('s-top', 'f1', 'top', 'top', 'function', 5, 6);
         INSERT INTO edges (id, source_id, target_id, target_name, kind, resolution)
           VALUES ('e1', 's-top', 's-mid', 'mid', 'call', 'exact');",
    )
    .expect("seed db");

    baseline = b"def mid():\n    # caf\xe9 updated\n    return 2\n\ndef top():\n    return mid()\n"
        .to_vec();
    std::fs::write(root.join("a.py"), &baseline).expect("edit");

    let mut no_refresh = |_c: &mut Connection| Ok::<String, String>(String::new());
    let result = compute_blast(
        &mut conn,
        &root.to_string_lossy(),
        None,
        false,
        500,
        &mut no_refresh,
    )
    .expect("blast");

    assert_eq!(result.seeds.len(), 1);
    assert_eq!(result.seeds[0].name, "mid");
    assert_eq!(result.radius.len(), 1);
    assert_eq!(result.radius[0].symbol, "top");
}

#[test]
fn base_diff_maps_head_hunks_correctly_under_dirty_working_tree() {
    let scratch = ScratchDir::new("dirty-base");
    let root = scratch.path();
    init_repo(root);
    let main_src = "def first():\n    return 1\n\n\n\n\n\n\n\n\ndef target():\n    return 1\n\ndef caller():\n    return target()\n";
    std::fs::write(root.join("a.py"), main_src).expect("write");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "main"]);

    git(root, &["checkout", "-qb", "feat"]);
    let head_src = main_src.replace("def target():\n    return 1", "def target():\n    return 2");
    std::fs::write(root.join("a.py"), &head_src).expect("write head");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "edit target"]);

    // Insert 10 uncommitted lines above everything in the working tree so WT spans shift by +10.
    let wt_src = format!("{}{head_src}", "# pad\n".repeat(10));
    std::fs::write(root.join("a.py"), &wt_src).expect("write wt");

    // Case 1: DB was built at main and refreshed to the dirty working tree.
    let mut conn = open_store(root);
    let main_hash = sha256_hex(main_src.as_bytes());
    let wt_hash = sha256_hex(wt_src.as_bytes());
    conn.execute(
        "INSERT INTO repos (id, name, path, language) VALUES ('r', 'r', '.', 'python')",
        [],
    )
    .expect("repo");
    conn.execute(
        "INSERT INTO files (id, repo_id, path, language, hash) VALUES ('f1', 'r', 'a.py', 'python', ?1)",
        rusqlite::params![main_hash],
    )
    .expect("file");
    conn.execute_batch(
        "INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end)
           VALUES ('s-first', 'f1', 'first', 'first', 'function', 1, 2),
                  ('s-target', 'f1', 'target', 'target', 'function', 11, 12),
                  ('s-caller', 'f1', 'caller', 'caller', 'function', 14, 15);
         INSERT INTO edges (id, source_id, target_id, target_name, kind, resolution)
           VALUES ('e1', 's-caller', 's-target', 'target', 'call', 'exact');",
    )
    .expect("symbols");

    let wt_hash_clone = wt_hash.clone();
    let mut refresh = |c: &mut Connection| -> Result<String, String> {
        c.execute(
            "UPDATE files SET hash = ?1 WHERE id = 'f1'",
            rusqlite::params![wt_hash_clone],
        )
        .map_err(|e| e.to_string())?;
        c.execute_batch(
            "UPDATE symbols SET line_start = 11, line_end = 12 WHERE id = 's-first';
             UPDATE symbols SET line_start = 21, line_end = 22 WHERE id = 's-target';
             UPDATE symbols SET line_start = 24, line_end = 25 WHERE id = 's-caller';",
        )
        .map_err(|e| e.to_string())?;
        Ok(String::new())
    };
    let result = compute_blast(
        &mut conn,
        &root.to_string_lossy(),
        Some("main"),
        false,
        500,
        &mut refresh,
    )
    .expect("blast");

    let seed_names: Vec<&str> = result.seeds.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(seed_names, vec!["target"]);
    assert_eq!(result.radius.len(), 1);
    assert_eq!(result.radius[0].symbol, "caller");

    // Case 2: DB already matched HEAD before refresh mutated it to WT spans.
    let head_hash = sha256_hex(head_src.as_bytes());
    conn.execute(
        "UPDATE files SET hash = ?1 WHERE id = 'f1'",
        rusqlite::params![head_hash],
    )
    .expect("head hash");
    conn.execute_batch(
        "UPDATE symbols SET line_start = 1, line_end = 2 WHERE id = 's-first';
         UPDATE symbols SET line_start = 11, line_end = 12 WHERE id = 's-target';
         UPDATE symbols SET line_start = 14, line_end = 15 WHERE id = 's-caller';",
    )
    .expect("head spans");
    let result_head = compute_blast(
        &mut conn,
        &root.to_string_lossy(),
        Some("main"),
        false,
        500,
        &mut refresh,
    )
    .expect("blast head");
    let head_seed_names: Vec<&str> = result_head.seeds.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(head_seed_names, vec!["target"]);
    assert_eq!(result_head.radius.len(), 1);
    assert_eq!(result_head.radius[0].symbol, "caller");
}

#[test]
fn deleted_file_dependents_keep_exact_pre_refresh_annotation() {
    let scratch = ScratchDir::new("del-annotate");
    let root = scratch.path();
    init_repo(root);
    std::fs::write(
        root.join("gone.py"),
        "def helper():\n    return 1\n\ndef unused_sibling():\n    return 2\n\ndef entry():\n    return helper()\n",
    )
    .expect("write gone");
    std::fs::write(
        root.join("keep.py"),
        "def consumer():\n    return helper()\n",
    )
    .expect("write keep");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);

    let mut conn = open_store(root);
    conn.execute_batch(
        "INSERT INTO repos (id, name, path, language) VALUES ('r', 'r', '.', 'python');
         INSERT INTO files (id, repo_id, path, language)
           VALUES ('f-gone', 'r', 'gone.py', 'python'),
                  ('f-keep', 'r', 'keep.py', 'python');
         INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end)
           VALUES ('s-helper', 'f-gone', 'helper', 'helper', 'function', 1, 2),
                  ('s-unused', 'f-gone', 'unused_sibling', 'unused_sibling', 'function', 4, 5),
                  ('s-entry', 'f-gone', 'entry', 'entry', 'function', 7, 8),
                  ('s-consumer', 'f-keep', 'consumer', 'consumer', 'function', 1, 2);
         INSERT INTO edges (id, source_id, target_id, target_name, kind, resolution)
           VALUES ('e1', 's-entry', 's-helper', 'helper', 'call', 'exact'),
                  ('e2', 's-consumer', 's-helper', 'helper', 'call', 'exact');",
    )
    .expect("seed db");

    std::fs::remove_file(root.join("gone.py")).expect("delete");

    // Mirror incremental delete: null incoming cross-file edges and drop the deleted file's rows.
    let mut refresh = |c: &mut Connection| -> Result<String, String> {
        c.execute_batch(
            "UPDATE edges SET target_id = NULL, resolution = 'unresolved'
               WHERE target_id IN (SELECT id FROM symbols WHERE file_id = 'f-gone');
             DELETE FROM edges WHERE source_id IN (SELECT id FROM symbols WHERE file_id = 'f-gone');
             DELETE FROM symbols WHERE file_id = 'f-gone';
             DELETE FROM files WHERE id = 'f-gone';",
        )
        .map_err(|e| e.to_string())?;
        Ok(String::new())
    };
    let result = compute_blast(
        &mut conn,
        &root.to_string_lossy(),
        None,
        false,
        500,
        &mut refresh,
    )
    .expect("blast");

    let entry = result
        .radius
        .iter()
        .find(|r| r.symbol == "entry")
        .expect("entry dependent");
    assert_eq!(entry.symbol_id.as_deref(), Some("s-entry"));
    assert_eq!(entry.depends_on, vec!["helper"]);
    assert_eq!(entry.depends_on_ids, vec!["s-helper"]);
    assert_eq!(entry.resolution, "exact");

    let consumer = result
        .radius
        .iter()
        .find(|r| r.symbol == "consumer")
        .expect("consumer dependent");
    assert_eq!(consumer.symbol_id.as_deref(), Some("s-consumer"));
    assert_eq!(consumer.depends_on, vec!["helper"]);
    assert_eq!(consumer.depends_on_ids, vec!["s-helper"]);
    assert_eq!(consumer.resolution, "exact");
}

#[test]
fn single_hunk_spanning_siblings_seeds_every_innermost_symbol() {
    let scratch = ScratchDir::new("siblings");
    let root = scratch.path();
    init_repo(root);
    std::fs::write(root.join("a.py"), "# empty\n").expect("write");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);

    let rewritten = "def alpha():\n    return 1\n\ndef beta():\n    return 2\n\nclass Svc:\n    def m1(self):\n        return 3\n    def m2(self):\n        return 4\n";
    std::fs::write(root.join("a.py"), rewritten).expect("edit");

    let mut conn = open_store(root);
    conn.execute_batch(
        "INSERT INTO repos (id, name, path, language) VALUES ('r', 'r', '.', 'python');
         INSERT INTO files (id, repo_id, path, language) VALUES ('f1', 'r', 'a.py', 'python');
         INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end)
           VALUES ('s-alpha', 'f1', 'alpha', 'alpha', 'function', 1, 2),
                  ('s-beta', 'f1', 'beta', 'beta', 'function', 4, 5),
                  ('s-svc', 'f1', 'Svc', 'Svc', 'class', 7, 11),
                  ('s-m1', 'f1', 'm1', 'Svc.m1', 'method', 8, 9),
                  ('s-m2', 'f1', 'm2', 'Svc.m2', 'method', 10, 11);",
    )
    .expect("seed db");

    let mut no_refresh = |_c: &mut Connection| Ok::<String, String>(String::new());
    let result = compute_blast(
        &mut conn,
        &root.to_string_lossy(),
        None,
        false,
        500,
        &mut no_refresh,
    )
    .expect("blast");

    let seed_names: HashSet<&str> = result.seeds.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(
        seed_names,
        HashSet::from(["alpha", "beta", "m1", "m2"]),
        "every leaf sibling is seeded and enclosing class Svc is excluded"
    );
}

#[test]
fn fuzzy_name_collision_row_is_ambiguous_and_scoped_to_matching_name() {
    let scratch = ScratchDir::new("fuzzy-collision");
    let root = scratch.path();
    init_repo(root);
    std::fs::write(
        root.join("a.py"),
        "class Foo:\n    def save(self):\n        return 1\n\ndef other():\n    return 2\n",
    )
    .expect("write");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);

    std::fs::write(
        root.join("a.py"),
        "class Foo:\n    def save(self):\n        return 10\n\ndef other():\n    return 20\n",
    )
    .expect("edit");

    let mut conn = open_store(root);
    conn.execute_batch(
        "INSERT INTO repos (id, name, path, language) VALUES ('r', 'r', '.', 'python');
         INSERT INTO files (id, repo_id, path, language)
           VALUES ('f1', 'r', 'a.py', 'python'),
                  ('f2', 'r', 'b.py', 'python');
         INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end)
           VALUES ('s-foo-save', 'f1', 'save', 'Foo.save', 'method', 2, 3),
                  ('s-other', 'f1', 'other', 'other', 'function', 5, 6),
                  ('s-bar-save', 'f2', 'save', 'Bar.save', 'method', 1, 2),
                  ('s-baz', 'f2', 'baz', 'baz', 'function', 4, 5);
         INSERT INTO edges (id, source_id, target_id, target_name, kind, resolution)
           VALUES ('e1', 's-baz', 's-bar-save', 'save', 'call', 'exact');",
    )
    .expect("seed db");

    let mut no_refresh = |_c: &mut Connection| Ok::<String, String>(String::new());
    let result = compute_blast(
        &mut conn,
        &root.to_string_lossy(),
        None,
        true,
        500,
        &mut no_refresh,
    )
    .expect("blast");

    let baz = result
        .radius
        .iter()
        .find(|r| r.symbol == "baz")
        .expect("baz enters fuzzy radius");
    assert_eq!(baz.resolution, "ambiguous");
    assert_eq!(baz.depends_on, vec!["save"]);
    assert!(baz.depends_on_ids.is_empty());
}

#[test]
fn blast_mermaid_prefixes_statement_keywords_without_altering_normal_ids() {
    let result = BlastResult {
        basis_kind: "worktree".into(),
        basis_base: "HEAD".into(),
        basis_merge_base: None,
        changed_files: vec![],
        seeds: vec![
            BlastSeed {
                id: "s1".into(),
                name: "end".into(),
                qualified_name: Some("end".into()),
                kind: "function".into(),
                file_path: "src/a.rs".into(),
                repo: "r".into(),
                line_start: 1,
                line_end: 2,
                hunks: vec![],
            },
            BlastSeed {
                id: "s2".into(),
                name: "normal_fn".into(),
                qualified_name: Some("normal_fn".into()),
                kind: "function".into(),
                file_path: "src/a.rs".into(),
                repo: "r".into(),
                line_start: 4,
                line_end: 5,
                hunks: vec![],
            },
        ],
        areas: vec![],
        radius: vec![RadiusRow {
            symbol: "subgraph".into(),
            file: "src/b.rs".into(),
            repo: "r".into(),
            depth: 0,
            symbol_id: Some("s3".into()),
            depends_on: vec!["end".into(), "normal_fn".into()],
            depends_on_ids: vec!["s1".into(), "s2".into()],
            resolution: "exact".into(),
        }],
        cycles: vec![],
        unindexed_files: vec![],
        deleted_files: vec![],
        truncated: false,
        stale_graph: String::new(),
    };

    let mermaid = render_blast(&result, "mermaid").expect("mermaid");
    assert!(
        mermaid.contains("    n_end[\"end (src/a.rs)\"]"),
        "{mermaid}"
    );
    assert!(
        mermaid.contains("    normal_fn[\"normal_fn (src/a.rs)\"]"),
        "{mermaid}"
    );
    assert!(
        mermaid.contains("    n_subgraph[\"subgraph (src/b.rs)\"]"),
        "{mermaid}"
    );
    assert!(mermaid.contains("    n_end --> n_subgraph"), "{mermaid}");
    assert!(
        mermaid.contains("    normal_fn --> n_subgraph"),
        "{mermaid}"
    );
}

#[test]
fn blast_annotates_multi_depth_chains() {
    let scratch = ScratchDir::new("depth-chain");
    let root = scratch.path();
    init_repo(root);
    let baseline = "def leaf():\n    return 1\n\ndef mid():\n    return leaf()\n\ndef top():\n    return mid()\n";
    std::fs::write(root.join("a.py"), baseline).expect("write");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);

    let mut conn = open_store(root);
    conn.execute_batch(
        "INSERT INTO repos (id, name, path, language) VALUES ('r', 'r', '.', 'python');
         INSERT INTO files (id, repo_id, path, language) VALUES ('f1', 'r', 'a.py', 'python');
         INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end)
           VALUES ('s-leaf', 'f1', 'leaf', 'leaf', 'function', 1, 2),
                  ('s-mid', 'f1', 'mid', 'mid', 'function', 4, 5),
                  ('s-top', 'f1', 'top', 'top', 'function', 7, 8);
         INSERT INTO edges (id, source_id, target_id, target_name, kind, resolution)
           VALUES ('e1', 's-mid', 's-leaf', 'leaf', 'call', 'exact'),
                  ('e2', 's-top', 's-mid', 'mid', 'call', 'exact');",
    )
    .expect("seed db");

    let mut no_refresh = |_c: &mut Connection| Ok::<String, String>(String::new());

    // Edit `leaf`: multi-depth annotation exact.
    std::fs::write(root.join("a.py"), baseline.replace("return 1", "return 42"))
        .expect("edit leaf");
    let res_clean = compute_blast(
        &mut conn,
        &root.to_string_lossy(),
        None,
        false,
        500,
        &mut no_refresh,
    )
    .expect("blast clean");
    let mid = res_clean
        .radius
        .iter()
        .find(|r| r.symbol == "mid")
        .expect("mid");
    assert_eq!(
        (mid.depth, mid.depends_on.as_slice()),
        (0, &["leaf".to_string()][..])
    );
    let top = res_clean
        .radius
        .iter()
        .find(|r| r.symbol == "top")
        .expect("top");
    assert_eq!(
        (top.depth, top.depends_on.as_slice()),
        (1, &["mid".to_string()][..])
    );
}

#[test]
fn pure_deletion_skips_pre_refresh_seed_when_db_already_refreshed() {
    let scratch = ScratchDir::new("pure-del-stale-check");
    let root = scratch.path();
    init_repo(root);
    let baseline =
        "def alpha():\n    return 1\ndef beta():\n    return 2\ndef gamma():\n    return beta()\n";
    std::fs::write(root.join("a.py"), baseline).expect("write");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);

    let edited = "def alpha():\n    return 1\ndef gamma():\n    return beta()\n";
    let base_hash = sha256_hex(baseline.as_bytes());
    let edited_hash = sha256_hex(edited.as_bytes());

    // Worktree mode: DB already refreshed to edited file where gamma shifted into lines 3..=4.
    std::fs::write(root.join("a.py"), edited).expect("edit");
    let mut conn = open_store(root);
    conn.execute(
        "INSERT INTO repos (id, name, path, language) VALUES ('r', 'r', '.', 'python')",
        [],
    )
    .expect("repo");
    conn.execute(
        "INSERT INTO files (id, repo_id, path, language, hash) VALUES ('f1', 'r', 'a.py', 'python', ?1)",
        rusqlite::params![edited_hash],
    )
    .expect("file");
    conn.execute_batch(
        "INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end)
           VALUES ('s-alpha', 'f1', 'alpha', 'alpha', 'function', 1, 2),
                  ('s-gamma', 'f1', 'gamma', 'gamma', 'function', 3, 4);",
    )
    .expect("symbols");

    let mut no_refresh = |_c: &mut Connection| Ok::<String, String>(String::new());
    let wt_refreshed = compute_blast(
        &mut conn,
        &root.to_string_lossy(),
        None,
        false,
        500,
        &mut no_refresh,
    )
    .expect("worktree blast");
    assert!(
        wt_refreshed.seeds.is_empty(),
        "already-refreshed DB must not false-seed shifted surviving symbol: {:?}",
        wt_refreshed.seeds
    );

    // Commit the deletion on a feature branch to test `--base main`.
    git(root, &["checkout", "-qb", "feat"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "delete beta"]);

    // `--base main` with DB at HEAD (already past deletion): no false seed of gamma.
    let base_at_head = compute_blast(
        &mut conn,
        &root.to_string_lossy(),
        Some("main"),
        false,
        500,
        &mut no_refresh,
    )
    .expect("base blast at HEAD");
    assert!(
        base_at_head.seeds.is_empty(),
        "DB at HEAD must not false-seed shifted surviving symbol: {:?}",
        base_at_head.seeds
    );

    // `--base main` with DB still at merge-base: deleted symbol `beta` is seeded.
    conn.execute(
        "UPDATE files SET hash = ?1 WHERE id = 'f1'",
        rusqlite::params![base_hash],
    )
    .expect("base hash");
    conn.execute_batch(
        "DELETE FROM symbols;
         INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end)
           VALUES ('s-alpha', 'f1', 'alpha', 'alpha', 'function', 1, 2),
                  ('s-beta', 'f1', 'beta', 'beta', 'function', 3, 4),
                  ('s-gamma', 'f1', 'gamma', 'gamma', 'function', 5, 6);
         INSERT INTO edges (id, source_id, target_id, target_name, kind, resolution)
           VALUES ('e1', 's-gamma', 's-beta', 'beta', 'call', 'exact');",
    )
    .expect("base symbols");
    let edited_hash_clone = edited_hash.clone();
    let mut refresh_to_head = |c: &mut Connection| -> Result<String, String> {
        c.execute(
            "UPDATE files SET hash = ?1 WHERE id = 'f1'",
            rusqlite::params![edited_hash_clone],
        )
        .map_err(|e| e.to_string())?;
        c.execute_batch(
            "UPDATE edges SET target_id = NULL, resolution = 'unresolved' WHERE target_id = 's-beta';
             DELETE FROM symbols WHERE id = 's-beta';
             UPDATE symbols SET line_start = 3, line_end = 4 WHERE id = 's-gamma';",
        )
        .map_err(|e| e.to_string())?;
        Ok(String::new())
    };
    let base_at_old = compute_blast(
        &mut conn,
        &root.to_string_lossy(),
        Some("main"),
        false,
        500,
        &mut refresh_to_head,
    )
    .expect("base blast at merge-base");
    let seed_names: Vec<&str> = base_at_old.seeds.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(seed_names, vec!["beta"]);
    assert_eq!(base_at_old.radius.len(), 1);
    assert_eq!(base_at_old.radius[0].symbol, "gamma");
}
