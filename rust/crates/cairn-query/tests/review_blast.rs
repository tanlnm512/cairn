// F2
//! Regression tests for diff-seeded blast radius and review pack contracts.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use cairn_query::blast::{BlastResult, BlastSeed, RadiusRow, compute_blast, render_blast};
use cairn_query::graph;
use cairn_query::review::{
    build_pre_submit, capture_review_event, enrich_pack, has_blocking_matches,
};
use cairn_query::tools_km::{self, Bundle};
use rusqlite::Connection;
use serde_json::json;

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
    let status = Command::new("/usr/bin/git")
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

    let registry = graph::merged_registry(&[], &[]);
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
        &registry,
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

    let registry = graph::merged_registry(&[], &[]);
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
        &registry,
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

    let registry = graph::merged_registry(&[], &[]);
    let mut no_refresh = |_c: &mut Connection| Ok::<String, String>(String::new());
    let result = compute_blast(
        &mut conn,
        &root.to_string_lossy(),
        None,
        false,
        500,
        &registry,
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

    let registry = graph::merged_registry(&[], &[]);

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
        &registry,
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
        &registry,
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

    let registry = graph::merged_registry(&[], &[]);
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
        &registry,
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

    let registry = graph::merged_registry(&[], &[]);
    let mut no_refresh = |_c: &mut Connection| Ok::<String, String>(String::new());
    let result = compute_blast(
        &mut conn,
        &root.to_string_lossy(),
        None,
        false,
        500,
        &registry,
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

    let registry = graph::merged_registry(&[], &[]);
    let mut no_refresh = |_c: &mut Connection| Ok::<String, String>(String::new());
    let result = compute_blast(
        &mut conn,
        &root.to_string_lossy(),
        None,
        true,
        500,
        &registry,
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
        taint_paths: vec![],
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
fn review_pack_keys_compass_and_wiki_by_module_path_not_bare_stem() {
    let scratch = ScratchDir::new("pack-module-key");
    let root = scratch.path();
    let conn = open_store(root);
    let bundle = Bundle::new(root.join("knowledge"));
    std::fs::create_dir_all(bundle.root.join("compass")).expect("compass dir");
    std::fs::create_dir_all(bundle.root.join("wiki")).expect("wiki dir");

    std::fs::write(
        bundle.root.join("compass/a-models.md"),
        "---\ntype: Compass\ntitle: Models Guide\nresource: src/models\n---\nModels overview.\n",
    )
    .expect("write models compass");
    std::fs::write(
        bundle.root.join("compass/z-dashboard.md"),
        "---\ntype: Compass\ntitle: Dashboard Guide\nresource: rust/crates/cairn-cli/src/dashboard\n---\nDashboard overview.\n",
    )
    .expect("write dashboard compass");
    std::fs::write(
        bundle.root.join("compass/promoted-mod-abc123.md"),
        "---\ntype: Compass\ntitle: Promoted Note\nresource: rust/crates/cairn-cli/src/dashboard/mod\n---\nPromoted memory.\n",
    )
    .expect("write promoted memory");
    std::fs::write(
        bundle.root.join("wiki/models.md"),
        "---\ntype: Wiki-Article\ntitle: Models Wiki\n---\nmod mod mod models module modify.\n",
    )
    .expect("write models wiki");
    std::fs::write(
        bundle.root.join("wiki/dashboard.md"),
        "---\ntype: Wiki-Article\ntitle: Dashboard Wiki\n---\nArchitecture of rust/crates/cairn-cli/src/dashboard.\n",
    )
    .expect("write dashboard wiki");

    let blast = BlastResult {
        basis_kind: "merge-base".into(),
        basis_base: "main".into(),
        basis_merge_base: None,
        changed_files: vec![],
        seeds: vec![BlastSeed {
            id: "s1".into(),
            name: "serve_dashboard".into(),
            qualified_name: Some("dashboard::serve_dashboard".into()),
            kind: "function".into(),
            file_path: "rust/crates/cairn-cli/src/dashboard/mod.rs".into(),
            repo: "r".into(),
            line_start: 1,
            line_end: 5,
            hunks: vec![],
        }],
        areas: vec![],
        radius: vec![],
        cycles: vec![],
        unindexed_files: vec![],
        deleted_files: vec![],
        truncated: false,
        stale_graph: String::new(),
        taint_paths: vec![],
    };

    let pack = enrich_pack(&conn, &bundle, blast);
    assert_eq!(pack.compass.entries.len(), 1);
    assert!(pack.compass.entries[0].found);
    assert!(
        pack.compass.entries[0].guide.contains("Dashboard Guide"),
        "got: {}",
        pack.compass.entries[0].guide
    );
    assert!(!pack.compass.entries[0].guide.contains("Models Guide"));
    assert!(!pack.compass.entries[0].guide.contains("Promoted Note"));

    assert_eq!(pack.wiki.entries.len(), 1);
    assert!(pack.wiki.entries[0].found);
    assert!(
        pack.wiki.entries[0].pages.contains("Dashboard Wiki"),
        "got: {}",
        pack.wiki.entries[0].pages
    );
    assert!(!pack.wiki.entries[0].pages.contains("Models Wiki"));

    // Non-generic file stem still falls back to stem-named compass when full path misses.
    std::fs::write(
        bundle.root.join("compass/billing.md"),
        "---\ntype: Compass\ntitle: Billing Guide\n---\nBilling overview.\n",
    )
    .expect("write billing compass");
    let billing_blast = BlastResult {
        basis_kind: "merge-base".into(),
        basis_base: "main".into(),
        basis_merge_base: None,
        changed_files: vec![],
        seeds: vec![BlastSeed {
            id: "s2".into(),
            name: "charge".into(),
            qualified_name: Some("billing::charge".into()),
            kind: "function".into(),
            file_path: "src/payments/billing.rs".into(),
            repo: "r".into(),
            line_start: 1,
            line_end: 5,
            hunks: vec![],
        }],
        areas: vec![],
        radius: vec![],
        cycles: vec![],
        unindexed_files: vec![],
        deleted_files: vec![],
        truncated: false,
        stale_graph: String::new(),
        taint_paths: vec![],
    };
    let billing_pack = enrich_pack(&conn, &bundle, billing_blast);
    assert!(billing_pack.compass.entries[0].found);
    assert!(
        billing_pack.compass.entries[0]
            .guide
            .contains("Billing Guide")
    );
}

#[test]
fn capture_review_event_is_idempotent_on_exact_duplicate() {
    let scratch = ScratchDir::new("capture-idemp");
    let root = scratch.path();
    let conn = open_store(root);
    let bundle = Bundle::new(root.join("knowledge"));
    let payload = json!({
        "resolved": true,
        "file": "src/a.py",
        "line": null,
        "body": "Always validate store path cairn:pattern",
        "thread_url": "https://github.com/org/repo/pull/7"
    });

    let first = capture_review_event(&conn, &bundle, &payload).expect("first capture");
    assert!(first.recorded);
    assert!(first.duplicate_of.is_none());
    let count_after_first = bundle.list_concepts(Some("memory/")).len();
    assert_eq!(count_after_first, 1);

    let second = capture_review_event(&conn, &bundle, &payload).expect("second capture");
    assert!(!second.recorded, "exact duplicate must not record again");
    assert_eq!(second.duplicate_of, first.path);
    assert_eq!(
        bundle.list_concepts(Some("memory/")).len(),
        1,
        "exact duplicate must not create a second file"
    );

    // Same title (first line) with a different body records and reports the possible duplicate.
    let updated = json!({
        "resolved": true,
        "file": "src/a.py",
        "line": null,
        "body": "Always validate store path cairn:pattern\nExtra detail on follow-up.",
        "thread_url": "https://github.com/org/repo/pull/7"
    });
    let third = capture_review_event(&conn, &bundle, &updated).expect("third capture");
    assert!(third.recorded);
    assert_eq!(third.duplicate_of, first.path);
    assert_eq!(bundle.list_concepts(Some("memory/")).len(), 2);
}

#[test]
fn pre_submit_rejects_unrelated_short_token_memories_and_matches_relevant_ones() {
    let scratch = ScratchDir::new("pre-submit-precision");
    let root = scratch.path();
    init_repo(root);
    let base_src = "def run():\n    return 1\n\ndef compute_order_total():\n    return 2\n";
    std::fs::write(root.join("main.py"), base_src).expect("write");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "main"]);

    git(root, &["checkout", "-qb", "feat"]);
    let edited = "def run():\n    return 10\n\ndef compute_order_total():\n    return 20\n";
    std::fs::write(root.join("main.py"), edited).expect("edit");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "update"]);

    let mut conn = open_store(root);
    conn.execute_batch(
        "INSERT INTO repos (id, name, path, language) VALUES ('r', 'r', '.', 'python');
         INSERT INTO files (id, repo_id, path, language) VALUES ('f1', 'r', 'main.py', 'python');
         INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end)
           VALUES ('s-run', 'f1', 'run', 'run', 'function', 1, 2),
                  ('s-total', 'f1', 'compute_order_total', 'compute_order_total', 'function', 4, 5);",
    )
    .expect("seed db");

    let bundle = Bundle::new(root.join("knowledge"));
    // Unrelated mistake mentioning "run" and "main" as ordinary English words.
    tools_km::capture_memory(
        &conn,
        &bundle,
        "mistake",
        "Never run database migrations on main branch",
        "Wait for CI to run before merging to main.",
        None,
        0.8,
        None,
        None,
        None,
    )
    .expect("unrelated mistake");
    // Unrelated mistake mentioning only one word of a compound symbol name.
    tools_km::capture_memory(
        &conn,
        &bundle,
        "mistake",
        "Check order status before cancelling",
        "Order cancellation must verify payment state.",
        None,
        0.8,
        None,
        None,
        None,
    )
    .expect("unrelated compound mistake");
    // Relevant pattern referencing the exact symbol name.
    tools_km::capture_memory(
        &conn,
        &bundle,
        "pattern",
        "Preserve rounding in compute_order_total",
        "Always round cents inside `compute_order_total`.",
        None,
        0.8,
        None,
        None,
        None,
    )
    .expect("relevant pattern");

    let registry = graph::merged_registry(&[], &[]);
    let mut no_refresh = |_c: &mut Connection| Ok::<String, String>(String::new());
    let pre = build_pre_submit(
        &mut conn,
        &root.to_string_lossy(),
        &bundle,
        false,
        &registry,
        &mut no_refresh,
    )
    .expect("pre-submit");

    assert!(has_blocking_matches(&pre));
    let titles: Vec<&str> = pre
        .memories
        .entries
        .iter()
        .flat_map(|e| e.matches.iter().map(|m| m.title.as_str()))
        .collect();
    assert_eq!(titles, vec!["Preserve rounding in compute_order_total"]);
}

#[test]
fn blast_annotates_multi_depth_chains_and_gates_taint_paths_on_seeds() {
    let scratch = ScratchDir::new("depth-taint");
    let root = scratch.path();
    init_repo(root);
    let baseline = "def leaf():\n    return 1\n\ndef mid():\n    return leaf()\n\ndef top():\n    return mid()\n\ndef tainted_entry():\n    return read_input()\n";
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
                  ('s-top', 'f1', 'top', 'top', 'function', 7, 8),
                  ('s-entry', 'f1', 'tainted_entry', 'tainted_entry', 'function', 10, 11),
                  ('s-sink-caller', 'f1', 'run_sink', 'run_sink', 'function', 13, 14);
         INSERT INTO edges (id, source_id, target_id, target_name, kind, resolution)
           VALUES ('e1', 's-mid', 's-leaf', 'leaf', 'call', 'exact'),
                  ('e2', 's-top', 's-mid', 'mid', 'call', 'exact'),
                  ('e3', 's-entry', NULL, 'read_input', 'call', 'unresolved'),
                  ('e4', 's-entry', 's-sink-caller', 'run_sink', 'call', 'exact'),
                  ('e5', 's-sink-caller', NULL, 'exec_sql', 'call', 'unresolved');",
    )
    .expect("seed db");

    let registry = (
        vec![("custom_src".to_string(), vec!["read_input".to_string()])],
        vec![("custom_sink".to_string(), vec!["exec_sql".to_string()])],
    );
    let mut no_refresh = |_c: &mut Connection| Ok::<String, String>(String::new());

    // Edit `leaf` (unrelated to taint): multi-depth annotation exact, zero taint paths.
    std::fs::write(root.join("a.py"), baseline.replace("return 1", "return 42"))
        .expect("edit leaf");
    let res_clean = compute_blast(
        &mut conn,
        &root.to_string_lossy(),
        None,
        false,
        500,
        &registry,
        &mut no_refresh,
    )
    .expect("blast clean");
    assert!(res_clean.taint_paths.is_empty());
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

    // Edit `tainted_entry` (calls taint source): taint path is reported.
    std::fs::write(
        root.join("a.py"),
        baseline.replace("return read_input()", "x = read_input()\n    return x"),
    )
    .expect("edit entry");
    let res_tainted = compute_blast(
        &mut conn,
        &root.to_string_lossy(),
        None,
        false,
        500,
        &registry,
        &mut no_refresh,
    )
    .expect("blast tainted");
    assert_eq!(res_tainted.taint_paths.len(), 1);
    assert_eq!(res_tainted.taint_paths[0].hops[0].symbol, "tainted_entry");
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

    let registry = graph::merged_registry(&[], &[]);
    let mut no_refresh = |_c: &mut Connection| Ok::<String, String>(String::new());
    let wt_refreshed = compute_blast(
        &mut conn,
        &root.to_string_lossy(),
        None,
        false,
        500,
        &registry,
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
        &registry,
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
        &registry,
        &mut refresh_to_head,
    )
    .expect("base blast at merge-base");
    let seed_names: Vec<&str> = base_at_old.seeds.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(seed_names, vec!["beta"]);
    assert_eq!(base_at_old.radius.len(), 1);
    assert_eq!(base_at_old.radius[0].symbol, "gamma");
}

#[test]
fn capture_review_event_serializes_duplicate_check_under_bundle_lock() {
    let scratch = ScratchDir::new("capture-lock");
    let root = scratch.path();
    let conn = open_store(root);
    let bundle_root = root.join("knowledge");
    let bundle = Bundle::new(bundle_root.clone());
    let payload = json!({
        "resolved": true,
        "file": "src/a.py",
        "line": null,
        "body": "Serialize duplicate check cairn:pattern",
        "thread_url": "https://github.com/org/repo/pull/19"
    });

    let guard = bundle.lock().expect("outer lock");
    let ready = std::sync::Arc::new(std::sync::Barrier::new(2));
    let ready_worker = std::sync::Arc::clone(&ready);
    let db_path = root.join("store.kg");
    let worker_payload = payload.clone();
    let handle = std::thread::spawn(move || {
        let worker_conn = cairn_store::schema::open_initialized(&db_path).expect("worker store");
        let worker_bundle = Bundle::new(bundle_root);
        ready_worker.wait();
        capture_review_event(&worker_conn, &worker_bundle, &worker_payload)
    });

    ready.wait();
    std::thread::sleep(std::time::Duration::from_millis(150));
    let first = capture_review_event(&conn, &bundle, &payload).expect("first capture");
    assert!(first.recorded);
    drop(guard);

    let second = handle.join().expect("worker join").expect("second capture");
    assert!(
        !second.recorded,
        "contending capture must see the committed duplicate after lock release"
    );
    assert_eq!(second.duplicate_of, first.path);
    assert_eq!(bundle.list_concepts(Some("memory/")).len(), 1);
}
