// F4
//! CLI contracts of the knowledge, workflow, skill, and term commands.

mod common;
use common::*;

use std::path::{Path, PathBuf};

/// `lib/mod.py`: `entry` calls `helper`; `one` stands alone.
const CALL_CHAIN: &str =
    "def one():\n    return 1\n\n\ndef entry():\n    helper()\n\n\ndef helper():\n    return 1\n";

/// Run `cairn` from the fixture workspace under its pinned home; `env` adds store overrides.
fn cli(fx: &Fixture, args: &[&str], env: &[(&str, &str)]) -> Run {
    run_cairn(&fx.home, Some(&fx.ws), env, args, None)
}

fn path_text(path: &Path) -> String {
    path.to_str().expect("utf8 path").to_string()
}

/// Build the fixture store over a `lib/` module holding `CALL_CHAIN`; the
/// repository root keeps no symbol of its own.
fn build_chain(fx: &Fixture) {
    let lib = fx.repo.join("lib");
    std::fs::create_dir_all(&lib).expect("lib dir");
    std::fs::write(lib.join("mod.py"), CALL_CHAIN).expect("source");
    std::fs::write(
        fx.repo.join("mod.py"),
        "# no symbols at the repository root\n",
    )
    .expect("root");
    fx.build();
}

/// An empty bundle directory under the workspace; `(path, text)` for the env.
fn bundle(fx: &Fixture) -> (PathBuf, String) {
    let bundle = fx.ws.join(".bundle");
    std::fs::create_dir_all(&bundle).expect("bundle dir");
    let text = path_text(&bundle);
    (bundle, text)
}

/// A minimal OKF concept file at `path`.
fn seed_concept(path: &Path, front: &str, body: &str) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("concept dir");
    std::fs::write(path, format!("---\n{front}---\n\n{body}\n")).expect("concept");
}

/// A tribal memory about `lib/`, long enough to be split into a reference file.
fn seed_long_memory(bundle: &Path) -> PathBuf {
    let path = bundle.join("memory/tribal/lib-rule.md");
    seed_concept(
        &path,
        "type: tribal-decision\ntitle: lib helper rule\nmemory_tier: tribal\nmemory_type: decision\n",
        &"The lib entry calls helper.\n".repeat(400),
    );
    path
}

/// A workflow at `knowledge/workflow/<slug>.md` whose steps are `(name, symbol)` pairs.
fn seed_workflow(
    bundle: &Path,
    slug: &str,
    resource: Option<&str>,
    steps: &[(&str, &str)],
) -> PathBuf {
    let mut front = format!("type: Knowledge-workflow\ntitle: {slug}\n");
    if let Some(resource) = resource {
        front.push_str(&format!("resource: {resource}\n"));
    }
    front.push_str("doc_status: active\nsteps:\n");
    for (name, symbol) in steps {
        front.push_str(&format!("- name: {name}\n  symbol: {symbol}\n"));
    }
    let path = bundle.join("knowledge/workflow").join(format!("{slug}.md"));
    seed_concept(&path, &front, &format!("# {slug}\n"));
    path
}

/// Sorted entry names of `dir`; empty when it does not exist.
fn sorted_names(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    names
}

/// Restores a directory's permissions when dropped, panic or not.
#[cfg(unix)]
struct Writable(PathBuf);

#[cfg(unix)]
impl Drop for Writable {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
    }
}

/// Make `dir` read-only until the returned guard drops.
#[cfg(unix)]
fn read_only(dir: &Path) -> Writable {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555)).expect("read-only dir");
    Writable(dir.to_path_buf())
}

// --- knowledge documents through search --------------------------------------

#[test]
fn docs_search_threshold_filters_knowledge_vector_hits_inclusively() {
    let fx = Fixture::new("k-threshold");
    fx.build();
    let (_, knowledge) = bundle(&fx);
    let env = [("CAIRN_KNOWLEDGE", knowledge.as_str())];
    let added = cli(
        &fx,
        &[
            "knowledge",
            "add",
            "--title",
            "Alpha beta",
            "--body",
            "Gamma delta.",
        ],
        &env,
    );
    assert!(added.ok(), "{}", added.report());
    let embedded = cli(&fx, &["knowledge", "embed", "--db", &fx.db], &env);
    assert!(embedded.ok(), "{}", embedded.report());

    // A one-token query whose hash vector is orthogonal to the document's scores
    // exactly 0.0: kept at threshold 0, dropped at any positive threshold.
    let document = cairn_query::tools_search::hash_vec("alpha beta gamma delta");
    let query = ["zzzqqqxyzzy", "qqqzzzxyzzy", "xyzzyqqqzzz"]
        .into_iter()
        .find(|token| {
            let vector = cairn_query::tools_search::hash_vec(token);
            vector.iter().zip(&document).all(|(a, b)| a * b == 0.0)
        })
        .expect("a query token orthogonal to the document");
    let search = |threshold: &str| {
        let out = cli(
            &fx,
            &[
                "search",
                query,
                "--scope",
                "docs",
                "--mode",
                "semantic",
                "--json",
                "--threshold",
                threshold,
                "--db",
                &fx.db,
            ],
            &env,
        );
        let doc: serde_json::Value = serde_json::from_str(&out.stdout)
            .unwrap_or_else(|e| panic!("{threshold}: search JSON ({e}): {}", out.report()));
        (out, doc["hits"].as_array().expect("hits array").clone())
    };
    let (kept, hits) = search("0");
    assert!(kept.ok(), "{}", kept.report());
    let titles: Vec<&str> = hits
        .iter()
        .filter_map(|hit| hit["title"].as_str())
        .collect();
    assert_eq!(titles, ["Alpha beta"], "a 0.0 hit survives threshold 0");
    for threshold in ["1.0", "0.3"] {
        let (dropped, hits) = search(threshold);
        assert_eq!(dropped.code, Some(1), "{threshold}: {}", dropped.report());
        assert!(hits.is_empty(), "{threshold}: {hits:?}");
    }
}

// --- knowledge import --staged ------------------------------------------------

/// Write one markdown document under `docs/` and return the directory.
fn ingest_docs(fx: &Fixture, name: &str, front: &str) -> PathBuf {
    let docs = fx.ws.join("docs");
    std::fs::create_dir_all(&docs).expect("docs dir");
    std::fs::write(docs.join(name), format!("---\n{front}---\n\nBody text.\n")).expect("doc");
    docs
}

#[test]
fn knowledge_ingest_without_accepted_rows_writes_nothing_and_needs_no_store() {
    let fx = Fixture::new("ingest-noop");
    let docs = ingest_docs(
        &fx,
        "001-draft.md",
        "title: Draft decision\nstatus: draft\n",
    );
    let (_, knowledge) = bundle(&fx);
    let env = [
        ("CAIRN_KNOWLEDGE", knowledge.as_str()),
        ("CAIRN_DB", fx.db.as_str()),
    ];

    let out = cli(
        &fx,
        &[
            "knowledge",
            "import",
            "--staged",
            "--ingest",
            "--dir",
            &path_text(&docs),
        ],
        &env,
    );
    assert!(out.ok(), "{}", out.report());
    assert!(
        out.stdout
            .contains("Nothing to ingest: no accepted document to write."),
        "{}",
        out.stdout
    );
    assert!(
        out.stdout
            .contains("skipped: workspace/001-draft.md (status: draft)"),
        "the skip reason is shown: {}",
        out.stdout
    );
    assert!(
        !Path::new(&fx.db).exists(),
        "an approved run with nothing to write must not fabricate a store"
    );
    let mut home: Vec<String> = std::fs::read_dir(&fx.home)
        .expect("home")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    home.sort();
    assert_eq!(home, ["ws"], "no default store directory is created");
}

#[test]
fn knowledge_ingest_warns_when_documents_are_stored_unembedded() {
    let fx = Fixture::new("ingest-unembedded");
    fx.build();
    let docs = ingest_docs(&fx, "rule.md", "title: Payment rule\n");
    let (bundle, knowledge) = bundle(&fx);
    let out = cli(
        &fx,
        &[
            "knowledge",
            "import",
            "--staged",
            "--ingest",
            "--dir",
            &path_text(&docs),
        ],
        &[
            ("CAIRN_KNOWLEDGE", knowledge.as_str()),
            ("CAIRN_DB", fx.db.as_str()),
            ("CAIRN_EMBED_BACKEND", "server"),
        ],
    );
    assert!(out.ok(), "{}", out.report());
    assert!(
        out.stdout.contains("Wrote 1 document to the store."),
        "{}",
        out.stdout
    );
    assert!(
        out.stderr.contains("warning: semantic backend unavailable"),
        "an unavailable backend is announced: {}",
        out.stderr
    );
    assert!(
        cairn_query::tools_km::list_documents(
            &cairn_query::tools_km::Bundle::new(&bundle),
            None,
            None,
            None
        )
        .len()
            == 1,
        "the document is committed without its vector"
    );
}

#[test]
fn knowledge_ingest_staging_lines_mark_a_non_active_status() {
    let fx = Fixture::new("ingest-status");
    let docs = ingest_docs(
        &fx,
        "old-decision.md",
        "title: Old decision\nstatus: superseded\n",
    );
    let out = cli(
        &fx,
        &[
            "knowledge",
            "import",
            "--staged",
            "--dir",
            &path_text(&docs),
        ],
        &[],
    );
    assert!(out.ok(), "{}", out.report());
    let staged = out
        .stdout
        .lines()
        .find(|line| line.starts_with("  staged: "))
        .expect("a staged line");
    assert!(
        staged.ends_with(" [superseded]"),
        "a superseded source is staged as superseded: {staged}"
    );
}

#[test]
fn knowledge_ingest_usage_errors_exit_two() {
    let fx = Fixture::new("ingest-usage");
    let (_, knowledge) = bundle(&fx);
    let env = [("CAIRN_KNOWLEDGE", knowledge.as_str())];
    for args in [
        vec!["knowledge", "import", "--staged"],
        vec![
            "knowledge",
            "import",
            "--staged",
            "--file",
            "no-such-file.md",
        ],
        vec!["knowledge", "import", "--staged", "--dir", "no-such-dir"],
    ] {
        let out = cli(&fx, &args, &env);
        assert_eq!(out.code, Some(2), "{}: {}", args.join(" "), out.report());
        assert!(
            out.stderr
                .contains("Usage: cairn knowledge import [OPTIONS] [PATH]"),
            "{}",
            out.stderr
        );
    }
}

// --- knowledge workflow ------------------------------------------------------

/// `knowledge workflow add --title w` with the given `--step` values.
fn add_workflow(fx: &Fixture, bundle: &str, steps: &[&str]) -> Run {
    let mut args: Vec<&str> = vec!["knowledge", "workflow", "add", "--title", "w"];
    for step in steps {
        args.extend(["--step", step]);
    }
    cli(fx, &args, &[("CAIRN_KNOWLEDGE", bundle)])
}

#[test]
fn workflow_add_validates_its_step_sources() {
    let fx = Fixture::new("wf-add");
    let (bundle, knowledge) = bundle(&fx);
    let stored = bundle.join("knowledge/workflow/w.md");
    let usage_errors: [(&[&str], &str); 3] = [
        (&[], "--step (repeatable) or --steps-file required."),
        (&["a::b::c::d::e"], "has 5 fields"),
        (&["  ::do it"], "--step needs a name"),
    ];
    for (steps, expected) in usage_errors {
        let out = add_workflow(&fx, &knowledge, steps);
        assert_eq!(out.code, Some(2), "{steps:?}: {}", out.report());
        assert!(out.stderr.contains(expected), "{steps:?}: {}", out.stderr);
        assert!(!stored.exists(), "{steps:?} stored a workflow");
    }

    let files: [(&str, &str, &str); 3] = [
        (
            "unknown.yaml",
            "- name: a\n  notes: stray\n",
            "unknown step key notes",
        ),
        (
            "empty.yaml",
            "[]\n",
            "must contain a YAML/JSON list of step dicts",
        ),
        (
            "twice.yaml",
            "- name: a\n---\n- name: b\n",
            "holds 2 YAML documents",
        ),
    ];
    for (name, content, expected) in files {
        let path = fx.ws.join(name);
        std::fs::write(&path, content).expect("steps file");
        let out = cli(
            &fx,
            &[
                "knowledge",
                "workflow",
                "add",
                "--title",
                "w",
                "--steps-file",
                &path_text(&path),
            ],
            &[("CAIRN_KNOWLEDGE", knowledge.as_str())],
        );
        assert_eq!(out.code, Some(2), "{name}: {}", out.report());
        assert!(out.stderr.contains(expected), "{name}: {}", out.stderr);
        assert!(!stored.exists(), "{name} stored a workflow");
    }

    let trimmed = add_workflow(&fx, &knowledge, &["  Name  ::  do it  "]);
    assert!(trimmed.ok(), "{}", trimmed.report());
    let text = std::fs::read_to_string(&stored).expect("workflow");
    assert!(text.contains("1. **Name**\n   do it\n"), "{text}");

    let steps_file = fx.ws.join("steps.yaml");
    std::fs::write(&steps_file, "- name: From file\n").expect("steps file");
    let both = cli(
        &fx,
        &[
            "knowledge",
            "workflow",
            "add",
            "--title",
            "w",
            "--step",
            "Ignored",
            "--steps-file",
            &path_text(&steps_file),
        ],
        &[("CAIRN_KNOWLEDGE", knowledge.as_str())],
    );
    assert!(both.ok(), "{}", both.report());
    assert!(
        both.stderr
            .contains("warning: --step is ignored because --steps-file is given."),
        "{}",
        both.stderr
    );
    let text = std::fs::read_to_string(&stored).expect("workflow");
    assert!(
        text.contains("From file") && !text.contains("Ignored"),
        "{text}"
    );
}

#[test]
fn workflow_sync_usage_errors_exit_two() {
    let fx = Fixture::new("sync-usage");
    let (_, bundle) = bundle(&fx);
    let env = [("CAIRN_KNOWLEDGE", bundle.as_str())];
    for (args, expected) in [
        (
            vec!["knowledge", "workflow", "sync"],
            "provide a workflow ref",
        ),
        (
            vec!["knowledge", "workflow", "sync", "x", "--all"],
            "pass a workflow ref or --all, not both.",
        ),
        (
            vec!["knowledge", "workflow", "sync", "x", "--max-steps=0"],
            "invalid value '0' for '--max-steps <MAX_STEPS>'",
        ),
    ] {
        let out = cli(&fx, &args, &env);
        assert_eq!(out.code, Some(2), "{}: {}", args.join(" "), out.report());
        assert!(out.stderr.contains(expected), "{}", out.stderr);
        assert!(out.stdout.is_empty(), "{}", out.stdout);
    }
}

#[test]
fn workflow_sync_reports_a_single_ref_failure_on_stderr() {
    let fx = Fixture::new("sync-stderr");
    cairn_store::schema::open_initialized(Path::new(&fx.db)).expect("store");
    let (bundle, knowledge) = bundle(&fx);
    seed_workflow(&bundle, "no-resource", None, &[("Old", "gone")]);

    let out = cli(
        &fx,
        &["knowledge", "workflow", "sync", "no-resource"],
        &[
            ("CAIRN_KNOWLEDGE", knowledge.as_str()),
            ("CAIRN_DB", fx.db.as_str()),
        ],
    );
    assert_eq!(out.code, Some(1), "{}", out.report());
    assert!(out.stdout.is_empty(), "{}", out.stdout);
    assert!(
        out.stderr
            .contains("error: sync 'no-resource': Workflow has no resource"),
        "{}",
        out.stderr
    );
}

#[test]
fn workflow_sync_dry_run_previews_the_write_without_touching_the_store() {
    let fx = Fixture::new("sync-preview");
    build_chain(&fx);
    let (bundle, knowledge) = bundle(&fx);
    let syncable = seed_workflow(&bundle, "sync-me", Some("entry"), &[("Old", "gone")]);
    seed_workflow(&bundle, "no-resource", None, &[("Keep", "entry")]);
    let before = std::fs::read_to_string(&syncable).expect("workflow");
    let env = [
        ("CAIRN_KNOWLEDGE", knowledge.as_str()),
        ("CAIRN_DB", fx.db.as_str()),
    ];

    let preview = cli(
        &fx,
        &["knowledge", "workflow", "sync", "--dry-run", "sync-me"],
        &env,
    );
    assert!(preview.ok(), "{}", preview.report());
    assert!(
        preview.stdout.contains("1/1 step stale"),
        "{}",
        preview.stdout
    );
    assert!(
        preview.stdout.contains("Old: symbol 'gone' not found"),
        "{}",
        preview.stdout
    );
    assert!(
        preview.stdout.contains("would sync: 1 -> 2 steps (+2, -1)"),
        "{}",
        preview.stdout
    );
    assert!(
        preview.stdout.contains("added: entry, helper") && preview.stdout.contains("removed: Old"),
        "{}",
        preview.stdout
    );
    assert!(
        preview.stderr.contains("hint: omit --dry-run to sync."),
        "{}",
        preview.stdout
    );
    assert_eq!(
        std::fs::read_to_string(&syncable).expect("workflow"),
        before,
        "a dry run writes nothing"
    );

    let cannot = cli(
        &fx,
        &["knowledge", "workflow", "sync", "--dry-run", "no-resource"],
        &env,
    );
    assert!(cannot.ok(), "{}", cannot.report());
    assert!(
        cannot
            .stdout
            .contains("cannot sync: Workflow has no resource"),
        "{}",
        cannot.stdout
    );
    assert!(
        !cannot.stderr.contains("omit --dry-run"),
        "nothing invites a sync that cannot run: {}",
        cannot.stdout
    );

    let every = cli(
        &fx,
        &["knowledge", "workflow", "sync", "--dry-run", "--all"],
        &env,
    );
    assert!(every.ok(), "{}", every.report());
    assert!(
        every
            .stdout
            .contains("Sync preview for 2 workflows; nothing is written."),
        "{}",
        every.stdout
    );
    assert!(
        every.stdout.contains("would sync: 1 -> 2 steps (+2, -1)"),
        "{}",
        every.stdout
    );
    assert!(
        every
            .stdout
            .contains("cannot sync: Workflow has no resource"),
        "{}",
        every.stdout
    );

    // The real run writes exactly the previewed delta.
    let synced = cli(&fx, &["knowledge", "workflow", "sync", "sync-me"], &env);
    assert!(synced.ok(), "{}", synced.report());
    assert!(
        synced
            .stdout
            .contains("Synced 'sync-me' (knowledge/workflow/sync-me)"),
        "{}",
        synced.stdout
    );
    let after = std::fs::read_to_string(&syncable).expect("workflow");
    assert!(
        after.contains("name: entry") && after.contains("name: helper"),
        "{after}"
    );

    // A preview over a store that was never built names it instead of creating it.
    let absent = fx.ws.join("absent.kg");
    let missing = cli(
        &fx,
        &[
            "knowledge",
            "workflow",
            "sync",
            "--dry-run",
            "--all",
            "--db",
            &path_text(&absent),
        ],
        &env,
    );
    assert_eq!(missing.code, Some(1), "{}", missing.report());
    assert!(
        missing
            .stderr
            .contains(&format!("no graph DB at {}", absent.display())),
        "{}",
        missing.stderr
    );
    assert!(!absent.exists(), "a dry run must not create the store");
}

#[cfg(unix)]
#[test]
fn workflow_sync_all_fails_when_nothing_synced_and_isolates_hard_errors() {
    let fx = Fixture::new("sync-all");
    build_chain(&fx);
    let (bundle, knowledge) = bundle(&fx);
    let env = [
        ("CAIRN_KNOWLEDGE", knowledge.as_str()),
        ("CAIRN_DB", fx.db.as_str()),
    ];
    seed_workflow(&bundle, "first", None, &[("Old", "gone")]);
    seed_workflow(&bundle, "second", None, &[("Old", "gone")]);

    let skipped = cli(&fx, &["knowledge", "workflow", "sync", "--all"], &env);
    assert_eq!(skipped.code, Some(1), "{}", skipped.report());
    assert!(
        skipped
            .stdout
            .contains("Sync complete: 0 synced, 2 skipped."),
        "{}",
        skipped.stdout
    );

    seed_workflow(&bundle, "sync-one", Some("entry"), &[("Old", "gone")]);
    seed_workflow(&bundle, "sync-two", Some("entry"), &[("Old", "gone")]);
    let _restore = read_only(&bundle.join("knowledge/workflow"));

    let failed = cli(&fx, &["knowledge", "workflow", "sync", "--all"], &env);
    assert_eq!(failed.code, Some(1), "{}", failed.report());
    assert_eq!(
        failed.stderr.matches("error: ").count(),
        2,
        "every hard error is reported: {}",
        failed.stderr
    );
    assert!(
        failed
            .stdout
            .contains("Sync complete: 0 synced, 2 skipped, 2 failed."),
        "the loop reaches its summary: {}",
        failed.stdout
    );
}

// --- skill generate ----------------------------------------------------------

#[test]
fn skill_generate_accepts_repo_for_an_ambiguous_prefix() {
    let fx = Fixture::new("skill-repo");
    std::fs::create_dir_all(fx.repo.join("src")).expect("src dir");
    std::fs::write(fx.repo.join("src/a.py"), "def alpha():\n    return 1\n").expect("source");
    let twin = fx.ws.join("twin");
    std::fs::create_dir_all(twin.join(".git")).expect("repo marker");
    std::fs::create_dir_all(twin.join("src")).expect("src dir");
    std::fs::write(twin.join("src/b.py"), "def beta():\n    return 2\n").expect("source");
    fx.build();
    let (_, knowledge) = bundle(&fx);
    let out_dir = path_text(&fx.ws.join("skill"));
    let env = [("CAIRN_KNOWLEDGE", knowledge.as_str())];
    let generate = |extra: &[&str]| {
        let mut args: Vec<&str> = vec![
            "skill", "generate", "src", "--output", &out_dir, "--db", &fx.db,
        ];
        args.extend_from_slice(extra);
        cli(&fx, &args, &env)
    };

    let ambiguous = generate(&[]);
    assert_eq!(ambiguous.code, Some(1), "{}", ambiguous.report());
    assert!(
        ambiguous
            .stderr
            .contains("Unresolved selector: src: module 'src' exists in multiple repos"),
        "{}",
        ambiguous.stderr
    );

    let unknown = generate(&["--repo", "no-such-repo"]);
    assert_eq!(unknown.code, Some(1), "{}", unknown.report());
    assert!(
        unknown
            .stderr
            .contains("--repo 'no-such-repo' is not a repo in this store"),
        "{}",
        unknown.stderr
    );

    let picked = generate(&["--repo", "repo"]);
    assert!(picked.ok(), "{}", picked.report());
    let skill = std::fs::read_to_string(Path::new(&out_dir).join("SKILL.md")).expect("SKILL.md");
    assert!(
        skill.contains("alpha") && !skill.contains("beta"),
        "{skill}"
    );
}

#[test]
fn skill_generate_prunes_stale_references_and_leaves_no_temp_files() {
    let fx = Fixture::new("skill-prune");
    build_chain(&fx);
    let (bundle, knowledge) = bundle(&fx);
    let memory = seed_long_memory(&bundle);
    let out_dir = fx.ws.join("skill");
    let out = path_text(&out_dir);
    let env = [("CAIRN_KNOWLEDGE", knowledge.as_str())];
    let generate = || {
        cli(
            &fx,
            &["skill", "generate", "lib", "--output", &out, "--db", &fx.db],
            &env,
        )
    };

    let first = generate();
    assert!(first.ok(), "{}", first.report());
    let reference = out_dir.join("references/module-memory.md");
    assert!(
        reference.exists(),
        "a long section becomes a reference file"
    );
    assert_eq!(
        sorted_names(&out_dir.join("references")),
        ["module-memory.md"],
        "no temp leftover stays in references/"
    );
    assert!(
        std::fs::read_to_string(out_dir.join("SKILL.md"))
            .expect("SKILL.md")
            .contains("Full section: references/module-memory.md."),
        "SKILL.md points at the reference"
    );

    std::fs::remove_file(&memory).expect("drop the memory");
    let second = generate();
    assert!(second.ok(), "{}", second.report());
    assert!(
        !reference.exists(),
        "a reference this run does not emit is pruned"
    );
    let skill = std::fs::read_to_string(out_dir.join("SKILL.md")).expect("SKILL.md");
    assert!(!skill.contains("references/module-memory.md"), "{skill}");
    assert_eq!(
        sorted_names(&out_dir),
        ["SKILL.md", "references"],
        "no stale file or temp leftover stays in the skill directory"
    );
    assert!(
        sorted_names(&out_dir.join("references")).is_empty(),
        "the pruned references directory is empty"
    );
}

#[cfg(unix)]
#[test]
fn skill_generate_never_prunes_through_a_symlinked_references_directory() {
    let fx = Fixture::new("skill-symlink");
    build_chain(&fx);
    let (bundle, knowledge) = bundle(&fx);
    seed_long_memory(&bundle);
    let out_dir = fx.ws.join("skill");
    let out = path_text(&out_dir);
    // A hand-maintained skill whose `references` links to a directory the user owns.
    let shared = fx.ws.join("shared-references");
    std::fs::create_dir_all(&shared).expect("shared references");
    std::fs::write(shared.join("x.md"), "kept\n").expect("x.md");
    std::fs::create_dir_all(&out_dir).expect("skill directory");
    std::os::unix::fs::symlink(&shared, out_dir.join("references")).expect("symlink");

    let generated = cli(
        &fx,
        &["skill", "generate", "lib", "--output", &out, "--db", &fx.db],
        &[("CAIRN_KNOWLEDGE", knowledge.as_str())],
    );
    assert!(generated.ok(), "{}", generated.report());
    assert_eq!(
        sorted_names(&shared),
        ["module-memory.md", "x.md"],
        "the run writes its reference through the link and leaves the user's file alone"
    );
    assert_eq!(
        std::fs::read_to_string(shared.join("x.md")).expect("x.md"),
        "kept\n"
    );
}

#[test]
fn skill_generate_on_a_missing_store_never_creates_one() {
    let fx = Fixture::new("skill-store");
    let (_, knowledge) = bundle(&fx);
    let absent = fx.ws.join("absent.kg");

    let out = cli(
        &fx,
        &["skill", "generate", "lib", "--db", &path_text(&absent)],
        &[("CAIRN_KNOWLEDGE", knowledge.as_str())],
    );
    assert_eq!(out.code, Some(1), "{}", out.report());
    assert!(
        out.stderr
            .contains(&format!("no graph DB at {}", absent.display())),
        "{}",
        out.stderr
    );
    assert!(!absent.exists(), "a read must not create the store");
}

// --- term --------------------------------------------------------------------

#[test]
fn a_term_maps_a_business_word_until_it_is_removed() {
    let fx = Fixture::new("term-cli");
    build_chain(&fx);
    let (_, bundle) = bundle(&fx);
    let run = |args: &[&str], env: &[(&str, &str)]| {
        let store = ["--db", fx.db.as_str(), "--knowledge", bundle.as_str()];
        cli(&fx, &[args, &store[..]].concat(), env)
    };
    let story = ["story", "Start the kickoff"];
    let unmapped = |run: Run| {
        assert_eq!(run.code, Some(1), "{}", run.stderr);
        assert!(run.stdout.contains("No entry point"), "{}", run.stdout);
    };
    unmapped(run(&story, &[]));
    let search = ["search", "kickoff", "--scope", "code", "--mode", "keyword"];
    let nothing = run(&search, &[]);
    assert_eq!(nothing.code, Some(1), "{}", nothing.stdout);
    assert!(
        nothing
            .stderr
            .contains("cairn term add \"kickoff\" --code <code word>"),
        "{}",
        nothing.stderr
    );

    let add = ["term", "add", "Kickoff", "--code", "entry"];
    let refused = run(&add, &[("CAIRN_READ_ONLY", "1")]);
    assert_eq!(refused.code, Some(1), "{}", refused.stdout);
    let added = run(&add, &[]);
    assert_eq!(added.code, Some(0), "{}", added.stderr);
    let taken = run(
        &[
            "term", "add", "Launch", "--code", "one", "--alias", "kickoffs",
        ],
        &[],
    );
    assert_eq!(taken.code, Some(1), "{}", taken.stdout);
    assert!(taken.stderr.contains("already belongs"), "{}", taken.stderr);

    let mapped = run(&story, &[]);
    assert_eq!(mapped.code, Some(0), "{}", mapped.stderr);
    assert!(
        mapped.stdout.contains("Terms used: kickoff = entry"),
        "{}",
        mapped.stdout
    );
    unmapped(run(&["story", "Start the kickoff", "--no-terms"], &[]));
    let found = run(&search, &[]);
    assert_eq!(found.code, Some(0), "{}", found.stderr);
    assert!(
        found
            .stdout
            .lines()
            .nth(1)
            .is_some_and(|hit| { hit.starts_with("code ") && hit.contains("  function entry  ") }),
        "{}",
        found.stdout
    );
    assert!(
        found.stderr.contains("hint: Terms used: kickoff = entry."),
        "{}",
        found.stderr
    );

    assert_eq!(run(&["term", "remove", "kickoff"], &[]).code, Some(0));
    unmapped(run(&story, &[]));
}
