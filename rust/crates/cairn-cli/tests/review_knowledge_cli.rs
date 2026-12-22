// F4
//! CLI contracts of the knowledge, workflow, skill, compass, task, and wiki commands.

mod common;
use common::*;

use std::path::{Path, PathBuf};

/// `lib/mod.py`: `entry` calls `helper`; `one` stands alone.
const CALL_CHAIN: &str =
    "def one():\n    return 1\n\n\ndef entry():\n    helper()\n\n\ndef helper():\n    return 1\n";

/// A compass guide body that passes the critic over `CALL_CHAIN`.
const GUIDE_BODY: &str = "# What Does This Module Do?\n`entry` in `mod.py` starts the chain.\n\n\
                          # Common Modification Patterns\nEdit `mod.py`.\n\n\
                          # Build-Failure Patterns\nNone recorded.\n\n\
                          # Cross-Module Dependencies\nNone.\n\n\
                          # Tribal Knowledge\nNone.\n";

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

/// A compass guide `compass/<name>.md` with the given resource and body.
fn seed_guide(bundle: &Path, name: &str, resource: &str, body: &str) -> PathBuf {
    let path = bundle.join("compass").join(format!("{name}.md"));
    seed_concept(
        &path,
        &format!("type: Compass\ntitle: {name} guide\nresource: {resource}\n"),
        body,
    );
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

/// A fake agent CLI named `name`, first on the PATH value it returns.
#[cfg(unix)]
fn fake_agent(fx: &Fixture, name: &str, script: &str) -> String {
    use std::os::unix::fs::PermissionsExt as _;
    let bin = fx.ws.join("agent-bin");
    std::fs::create_dir_all(&bin).expect("bin dir");
    let path = bin.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).expect("fake agent");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("exec bit");
    format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    )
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

/// A queued task in `bundle`, created through the task library.
fn queued_task(bundle: &Path, kind: &str, resource: &str) -> cairn_query::tasks::Task {
    cairn_query::tasks::create_task(
        &cairn_query::tools_km::Bundle::new(bundle),
        kind,
        resource,
        yaml_rust2::yaml::Hash::new(),
        0,
    )
    .expect("task")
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

// --- knowledge ingest --------------------------------------------------------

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
            "ingest",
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
            "ingest",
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
        out.stdout.contains("Wrote 1 document(s) to the store."),
        "{}",
        out.stdout
    );
    assert!(
        out.stderr.contains("Warning: semantic backend unavailable"),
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
        &["knowledge", "ingest", "--dir", &path_text(&docs)],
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
        vec!["knowledge", "ingest"],
        vec!["knowledge", "ingest", "--file", "no-such-file.md"],
        vec!["knowledge", "ingest", "--dir", "no-such-dir"],
    ] {
        let out = cli(&fx, &args, &env);
        assert_eq!(out.code, Some(2), "{}: {}", args.join(" "), out.report());
        assert!(
            out.stderr
                .contains("Usage: cairn knowledge ingest [OPTIONS]"),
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
        (&["a::b::c::d::e"], "has 5 field(s)"),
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
            "unknown step key(s) notes",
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
            .contains("Warning: --step is ignored because --steps-file is given."),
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
            .contains("Could not sync 'no-resource': Workflow has no resource"),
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
        preview.stdout.contains("1/1 steps stale"),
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
        preview.stdout.contains("Run without --dry-run to sync."),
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
        !cannot.stdout.contains("Run without --dry-run"),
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
            .contains("Sync preview for 2 workflow(s); nothing is written."),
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
        failed.stderr.matches("  ERROR ").count(),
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
    let guide = seed_guide(&bundle, "lib", "lib", &"Guide line.\n".repeat(400));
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
    let reference = out_dir.join("references/module-compass.md");
    assert!(
        reference.exists(),
        "a long section becomes a reference file"
    );
    assert_eq!(
        sorted_names(&out_dir.join("references")),
        ["module-compass.md"],
        "no temp leftover stays in references/"
    );
    assert!(
        std::fs::read_to_string(out_dir.join("SKILL.md"))
            .expect("SKILL.md")
            .contains("Full section: references/module-compass.md."),
        "SKILL.md points at the reference"
    );

    std::fs::remove_file(&guide).expect("drop the guide");
    let second = generate();
    assert!(second.ok(), "{}", second.report());
    assert!(
        !reference.exists(),
        "a reference this run does not emit is pruned"
    );
    let skill = std::fs::read_to_string(out_dir.join("SKILL.md")).expect("SKILL.md");
    assert!(!skill.contains("references/module-compass.md"), "{skill}");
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
    seed_guide(&bundle, "lib", "lib", &"Guide line.\n".repeat(400));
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
        ["module-compass.md", "x.md"],
        "the run writes its reference through the link and leaves the user's file alone"
    );
    assert_eq!(
        std::fs::read_to_string(shared.join("x.md")).expect("x.md"),
        "kept\n"
    );
}

// --- compass -----------------------------------------------------------------

#[test]
fn compass_commands_follow_the_db_sibling_bundle_and_never_create_a_store() {
    let fx = Fixture::new("compass-store");
    build_chain(&fx);
    // A note in the guide beside --db: a regeneration carries it over.
    seed_guide(
        &fx.ws.join(".knowledge"),
        "lib",
        "lib",
        &format!("{GUIDE_BODY}\n## Notes\nsibling note\n"),
    );

    let preview = cli(
        &fx,
        &["compass", "generate", "lib", "--dry-run", "--db", &fx.db],
        &[],
    );
    assert!(preview.ok(), "{}", preview.report());
    assert!(
        preview.stdout.contains("sibling note"),
        "the bundle beside --db is the default: {}",
        preview.stdout
    );

    let other = fx.ws.join(".bundle");
    seed_guide(&other, "lib", "lib", GUIDE_BODY);
    let bundle = path_text(&other);
    let absent = fx.ws.join("absent.kg");
    let reads: [&[&str]; 8] = [
        &["compass", "validate"],
        &["compass", "gaps"],
        &["compass", "generate", "lib", "--dry-run"],
        &["compass", "flow", "entry"],
        &["compass", "flow-gaps"],
        &["skill", "generate", "lib"],
        &["wiki", "generate", "--dry-run"],
        &["wiki", "generate", "--llm", "--dry-run"],
    ];
    let absent_text = path_text(&absent);
    for base in reads {
        let mut args: Vec<&str> = base.to_vec();
        args.extend(["--db", absent_text.as_str()]);
        let out = cli(&fx, &args, &[("CAIRN_KNOWLEDGE", bundle.as_str())]);
        assert_eq!(out.code, Some(1), "{}: {}", args.join(" "), out.report());
        assert!(
            out.stderr
                .contains(&format!("no graph DB at {}", absent.display())),
            "{}: {}",
            args.join(" "),
            out.stderr
        );
        assert!(!absent.exists(), "{} fabricated a store", args.join(" "));
    }
}

#[test]
fn compass_listing_and_validation_skip_promoted_memories() {
    let fx = Fixture::new("compass-promoted");
    build_chain(&fx);
    let (bundle, knowledge) = bundle(&fx);
    seed_guide(&bundle, "lib", "lib", GUIDE_BODY);
    seed_concept(
        &bundle.join("compass/promoted-deploy-note-1.md"),
        "type: Compass\ntitle: promoted deploy note\nresource: lib/mod.py\n",
        "Deploy behind the flag.\n",
    );
    let env = [("CAIRN_KNOWLEDGE", knowledge.as_str())];

    let listed = cli(&fx, &["compass", "list"], &env);
    assert!(listed.ok(), "{}", listed.report());
    assert!(
        listed.stdout.contains("lib guide") && !listed.stdout.contains("promoted"),
        "a promoted memory is not a guide: {}",
        listed.stdout
    );

    let validated = cli(&fx, &["compass", "validate", "--db", &fx.db], &env);
    assert!(validated.ok(), "{}", validated.report());
    assert!(
        validated.stdout.contains("[OK] compass/lib") && !validated.stdout.contains("promoted"),
        "{}",
        validated.stdout
    );
}

#[test]
fn compass_validate_counts_each_error_once() {
    let fx = Fixture::new("compass-count");
    cairn_store::schema::open_initialized(Path::new(&fx.db)).expect("store");
    let (bundle, knowledge) = bundle(&fx);
    seed_guide(
        &bundle,
        "stale",
        "stale",
        "# What Does This Module Do?\nSee `no/such/a.py`.\n\n\
         # Common Modification Patterns\nEdit `no/such/b.py`.\n\n\
         # Build-Failure Patterns\nNone recorded.\n\n\
         # Cross-Module Dependencies\nNone.\n\n\
         # Tribal Knowledge\nNone.\n",
    );

    let out = cli(
        &fx,
        &["compass", "validate", "--db", &fx.db],
        &[("CAIRN_KNOWLEDGE", knowledge.as_str())],
    );
    assert_eq!(out.code, Some(1), "{}", out.report());
    assert_eq!(out.stdout.matches("ERROR: ").count(), 2, "{}", out.stdout);
    assert!(
        out.stdout
            .contains("2 total errors across 1 compass files."),
        "the count is per error, not per error and per failed file: {}",
        out.stdout
    );
}

#[test]
fn compass_flow_rejects_an_unknown_entry_id_and_out_of_range_numbers() {
    let fx = Fixture::new("compass-entry");
    build_chain(&fx);
    let (_, knowledge) = bundle(&fx);
    let env = [("CAIRN_KNOWLEDGE", knowledge.as_str())];

    let unknown = cli(
        &fx,
        &[
            "compass",
            "flow",
            "entry",
            "--entry-id",
            "no-such-id",
            "--dry-run",
            "--db",
            &fx.db,
        ],
        &env,
    );
    assert_eq!(unknown.code, Some(1), "{}", unknown.report());
    assert!(unknown.stdout.is_empty(), "{}", unknown.stdout);
    assert!(
        unknown
            .stderr
            .contains("unknown --entry-id 'no-such-id': no symbol in this store has that id."),
        "{}",
        unknown.stderr
    );

    let zero = cli(
        &fx,
        &[
            "compass",
            "flow",
            "entry",
            "--as-workflow",
            "--max-steps",
            "0",
            "--dry-run",
            "--db",
            &fx.db,
        ],
        &env,
    );
    assert_eq!(zero.code, Some(2), "{}", zero.report());
    for (args, expected) in [
        (
            vec!["compass", "flow-gaps", "--min-edges", "0"],
            "invalid value '0' for '--min-edges <MIN_EDGES>'",
        ),
        (
            vec!["compass", "flow-gaps", "--generate", "--limit=-1"],
            "invalid value '-1' for '--limit <LIMIT>'",
        ),
    ] {
        let out = cli(&fx, &args, &env);
        assert_eq!(out.code, Some(2), "{}: {}", args.join(" "), out.report());
        assert!(out.stderr.contains(expected), "{}", out.stderr);
    }

    let uncapped = cli(
        &fx,
        &["compass", "flow-gaps", "--limit", "3", "--db", &fx.db],
        &env,
    );
    assert!(uncapped.ok(), "{}", uncapped.report());
    assert!(
        uncapped
            .stdout
            .contains("(--limit applies only with --generate)"),
        "{}",
        uncapped.stdout
    );
}

#[cfg(unix)]
#[test]
fn compass_flow_as_workflow_reports_a_written_compass_when_the_workflow_fails() {
    let fx = Fixture::new("flow-workflow");
    build_chain(&fx);
    let (bundle, knowledge) = bundle(&fx);
    let workflows = bundle.join("knowledge/workflow");
    std::fs::create_dir_all(&workflows).expect("workflow dir");
    let _restore = read_only(&workflows);

    let out = cli(
        &fx,
        &["compass", "flow", "entry", "--as-workflow", "--db", &fx.db],
        &[("CAIRN_KNOWLEDGE", knowledge.as_str())],
    );
    assert_eq!(out.code, Some(1), "{}", out.report());
    assert!(
        bundle.join("compass/flow-entry.md").exists(),
        "the compass is written first: {}",
        out.report()
    );
    assert!(
        out.stdout
            .contains("Generated flow compass: compass/flow-entry"),
        "{}",
        out.stdout
    );
    assert!(
        out.stderr.contains(
            "Error: flow compass compass/flow-entry was written, but its workflow was not: "
        ),
        "the partial write is named as such: {}",
        out.stderr
    );
}

#[test]
fn compass_gaps_distinguishes_an_empty_store() {
    let fx = Fixture::new("compass-gaps");
    cairn_store::schema::open_initialized(Path::new(&fx.db)).expect("empty store");

    let out = cli(&fx, &["compass", "gaps", "--db", &fx.db], &[]);
    assert!(out.ok(), "{}", out.report());
    assert!(
        out.stdout
            .contains("No indexed symbols in the store: no modules to cover"),
        "{}",
        out.stdout
    );
}

#[test]
fn compass_flow_flags_ignored_with_use_llm_are_announced() {
    let fx = Fixture::new("compass-flags");
    build_chain(&fx);
    let (_, knowledge) = bundle(&fx);
    let env = [("CAIRN_KNOWLEDGE", knowledge.as_str())];

    let generated = cli(
        &fx,
        &[
            "compass",
            "generate",
            "lib",
            "--use-llm",
            "--show-rejections",
            "--dry-run",
            "--db",
            &fx.db,
        ],
        &env,
    );
    assert!(generated.ok(), "{}", generated.report());
    assert!(
        generated.stdout.contains(
            "(queue backend: revise cycles run in the task queue; there is no critic trace to show)"
        ),
        "{}",
        generated.stdout
    );

    let flowed = cli(
        &fx,
        &[
            "compass",
            "flow",
            "entry",
            "--use-llm",
            "--as-workflow",
            "--dry-run",
            "--db",
            &fx.db,
        ],
        &env,
    );
    assert!(flowed.ok(), "{}", flowed.report());
    assert!(
        flowed
            .stdout
            .contains("--as-workflow and --max-steps are ignored with --use-llm"),
        "{}",
        flowed.stdout
    );
}

#[cfg(unix)]
#[test]
fn compass_generate_use_llm_without_the_backend_on_path_uses_the_deterministic_guide() {
    let fx = Fixture::new("compass-nopath");
    build_chain(&fx);
    let (bundle, knowledge) = bundle(&fx);
    let empty_path = fx.ws.join("empty-path");
    std::fs::create_dir_all(&empty_path).expect("empty PATH dir");

    let out = cli(
        &fx,
        &["compass", "generate", "lib", "--use-llm", "--db", &fx.db],
        &[
            ("CAIRN_KNOWLEDGE", knowledge.as_str()),
            ("CAIRN_LLM_BACKEND", "claude"),
            ("PATH", &path_text(&empty_path)),
        ],
    );
    assert!(out.ok(), "{}", out.report());
    assert!(
        out.stderr
            .contains("LLM backend 'claude' not found on PATH"),
        "{}",
        out.stderr
    );
    assert!(
        out.stdout.contains("Generated compass: compass/lib"),
        "{}",
        out.stdout
    );
    assert!(
        bundle.join("compass/lib.md").exists(),
        "the guide is written"
    );
}

/// A fake `claude` that records a hook-child environment, then fails without a draft;
/// `(PATH directory, marker file)`.
#[cfg(unix)]
fn failing_agent(fx: &Fixture) -> (String, PathBuf) {
    let marker = fx.ws.join("hook-child.marker");
    let script = format!(
        "if [ \"$CAIRN_HOOK_CHILD\" = 1 ]; then printf child > '{}'; fi\n\
         printf 'login required\\n' >&2\nexit 3\n",
        marker.display()
    );
    (fake_agent(fx, "claude", &script), marker)
}

/// A thread that drops every task appearing under `bundle/_tasks` until `stop` is
/// set, so a run waiting on the queue for a draft falls through at once.
#[cfg(unix)]
fn task_dropper(
    fx: &Fixture,
    bundle: &Path,
) -> (
    std::thread::JoinHandle<()>,
    std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    let stop = Arc::new(AtomicBool::new(false));
    let running = Arc::clone(&stop);
    let (home, ws, bundle) = (fx.home.clone(), fx.ws.clone(), bundle.to_path_buf());
    let handle = std::thread::spawn(move || {
        let mut dropped = std::collections::HashSet::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !running.load(Ordering::Relaxed) && std::time::Instant::now() < deadline {
            for name in sorted_names(&bundle.join("_tasks")) {
                let Some(id) = name.strip_suffix(".md").map(str::to_string) else {
                    continue;
                };
                if dropped.insert(id.clone()) {
                    let out = run_cairn(
                        &home,
                        Some(&ws),
                        &[("CAIRN_KNOWLEDGE", path_text(&bundle))],
                        &["task", "drop", &id, "--force"],
                        None,
                    );
                    assert!(out.ok(), "drop {id}: {}", out.report());
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    });
    (handle, stop)
}

#[cfg(unix)]
#[test]
fn compass_generate_use_llm_falls_back_to_the_deterministic_guide() {
    let fx = Fixture::new("compass-fallback");
    build_chain(&fx);
    let (bundle, knowledge) = bundle(&fx);
    let (path, marker) = failing_agent(&fx);
    let (dropper, stop) = task_dropper(&fx, &bundle);

    let out = cli(
        &fx,
        &["compass", "generate", "lib", "--use-llm", "--db", &fx.db],
        &[
            ("CAIRN_KNOWLEDGE", knowledge.as_str()),
            ("CAIRN_LLM_BACKEND", "claude"),
            ("PATH", path.as_str()),
        ],
    );
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    dropper.join().expect("dropper");
    assert!(out.ok(), "{}", out.report());
    assert!(
        out.stdout
            .contains("Generated compass (deterministic-fallback): compass/lib"),
        "the critic-passing fallback is written: {}",
        out.stdout
    );
    assert!(
        out.stdout.contains(
            "LLM backend 'claude' produced no draft (agent CLI exited with status 3: login required"
        ),
        "{}",
        out.stdout
    );
    assert!(
        out.stdout.contains("Queued compass-synthesize task ")
            && out.stdout.contains(" while waiting on the agent CLI."),
        "the task queued while waiting is named: {}",
        out.stdout
    );
    assert!(
        bundle.join("compass/lib.md").exists(),
        "the guide is written"
    );
    assert!(marker.exists(), "the agent CLI runs as a hook child");
}

#[cfg(unix)]
#[test]
fn compass_generate_use_llm_dry_run_queues_nothing() {
    let fx = Fixture::new("compass-dry");
    build_chain(&fx);
    let (bundle, knowledge) = bundle(&fx);
    let (path, _) = failing_agent(&fx);

    let out = cli(
        &fx,
        &[
            "compass",
            "generate",
            "lib",
            "--use-llm",
            "--dry-run",
            "--db",
            &fx.db,
        ],
        &[
            ("CAIRN_KNOWLEDGE", knowledge.as_str()),
            ("CAIRN_LLM_BACKEND", "claude"),
            ("PATH", path.as_str()),
        ],
    );
    assert!(out.ok(), "{}", out.report());
    assert!(
        out.stdout
            .contains("Would write compass (deterministic-fallback): compass/lib"),
        "{}",
        out.stdout
    );
    assert!(
        out.stdout.contains("no task is queued in a dry run"),
        "{}",
        out.stdout
    );
    assert!(
        !bundle.join("_tasks").exists(),
        "a dry run writes no task: {:?}",
        sorted_names(&bundle)
    );
    assert!(
        !bundle.join("compass/lib.md").exists(),
        "a dry run writes no guide"
    );
}

#[cfg(unix)]
#[test]
fn compass_generate_use_llm_stores_a_scrubbed_agent_draft() {
    let fx = Fixture::new("compass-scrub");
    build_chain(&fx);
    let (bundle, knowledge) = bundle(&fx);
    let draft = fx.ws.join("draft.md");
    std::fs::write(
        &draft,
        format!("{GUIDE_BODY}<private>internal host list</private>\n"),
    )
    .expect("draft");
    let path = fake_agent(&fx, "claude", &format!("cat '{}'", draft.display()));

    let out = cli(
        &fx,
        &["compass", "generate", "lib", "--use-llm", "--db", &fx.db],
        &[
            ("CAIRN_KNOWLEDGE", knowledge.as_str()),
            ("CAIRN_LLM_BACKEND", "claude"),
            ("PATH", path.as_str()),
        ],
    );
    assert!(out.ok(), "{}", out.report());
    assert!(
        out.stdout.contains("Generated compass (llm): compass/lib"),
        "{}",
        out.stdout
    );
    let stored = std::fs::read_to_string(bundle.join("compass/lib.md")).expect("guide");
    assert!(
        stored.contains("[REDACTED]") && !stored.contains("<private>"),
        "agent output gets the same privacy floor as a queued result: {stored}"
    );
}

// --- task --------------------------------------------------------------------

#[test]
fn task_claim_hint_runs_with_the_owner_once() {
    let fx = Fixture::new("task-hint");
    cairn_store::schema::open_initialized(Path::new(&fx.db)).expect("store");
    let (bundle, knowledge) = bundle(&fx);
    let task = queued_task(&bundle, "skill-polish", "cairn-lib");
    let env = [
        ("CAIRN_KNOWLEDGE", knowledge.as_str()),
        ("CAIRN_DB", fx.db.as_str()),
    ];

    let claimed = cli(&fx, &["task", "claim", &task.id, "--as", "alice"], &env);
    assert!(claimed.ok(), "{}", claimed.report());
    let hint = claimed
        .stdout
        .lines()
        .find(|line| line.contains("cairn task complete"))
        .expect("the follow-up hint");
    assert_eq!(hint.matches("--as").count(), 1, "one --as: {hint}");
    assert!(hint.contains("--as alice"), "{hint}");

    // The hint, run as printed, completes the task under its owner.
    let result_file = fx.ws.join("result.md");
    std::fs::write(&result_file, "Polished skill text.\n").expect("result");
    let result_file = path_text(&result_file);
    let mut args: Vec<&str> = hint
        .split_whitespace()
        .skip(1)
        .map(|word| {
            if word == "<path>" {
                result_file.as_str()
            } else {
                word
            }
        })
        .collect();
    args.push("--db");
    args.push(&fx.db);
    let completed = cli(&fx, &args, &env);
    assert!(completed.ok(), "{}", completed.report());
    assert!(
        completed
            .stdout
            .contains(&format!("Task {} completed.", task.id)),
        "{}",
        completed.stdout
    );

    let other = queued_task(&bundle, "skill-polish", "cairn-other");
    let unowned = cli(&fx, &["task", "claim", &other.id], &env);
    assert!(unowned.ok(), "{}", unowned.report());
    assert!(
        unowned.stderr.contains("the claim is unowned"),
        "an unowned claim says so: {}",
        unowned.stderr
    );
}

#[test]
fn task_show_prints_the_output_spec_owner_and_the_next_step() {
    let fx = Fixture::new("task-show");
    let (bundle, knowledge) = bundle(&fx);
    let task = queued_task(&bundle, "wiki-catalog", "cairn");
    let env = [("CAIRN_KNOWLEDGE", knowledge.as_str())];

    let pending = cli(&fx, &["task", "show", &task.id], &env);
    assert!(pending.ok(), "{}", pending.report());
    assert!(
        pending.stdout.contains("## Output spec")
            && pending
                .stdout
                .contains("Refine the deterministic wiki outline"),
        "{}",
        pending.stdout
    );
    assert!(
        pending
            .stdout
            .contains(&format!("To process: `cairn task claim {}`", task.id)),
        "{}",
        pending.stdout
    );

    let claimed = cli(&fx, &["task", "claim", &task.id, "--as", "alice"], &env);
    assert!(claimed.ok(), "{}", claimed.report());
    let in_progress = cli(&fx, &["task", "show", &task.id], &env);
    assert!(in_progress.ok(), "{}", in_progress.report());
    assert!(
        in_progress
            .stdout
            .contains("assigned_to: alice   claimed_at: "),
        "the owner and claim time are shown: {}",
        in_progress.stdout
    );
    assert!(
        !in_progress.stdout.contains("To process:"),
        "a claimed task is not offered for claim: {}",
        in_progress.stdout
    );
    assert!(
        in_progress.stdout.contains(&format!(
            "Claimed; finish it with `cairn task complete {}`.",
            task.id
        )),
        "{}",
        in_progress.stdout
    );
}

#[test]
fn task_complete_rejects_two_result_sources_and_an_oversized_file() {
    let fx = Fixture::new("task-result");
    let (_, knowledge) = bundle(&fx);
    let env = [
        ("CAIRN_KNOWLEDGE", knowledge.as_str()),
        ("CAIRN_DB", fx.db.as_str()),
    ];
    let small = fx.ws.join("small.md");
    std::fs::write(&small, "Result.\n").expect("result");
    let both = cli(
        &fx,
        &[
            "task",
            "complete",
            "no-such-task",
            "--result",
            "inline",
            "--result-file",
            &path_text(&small),
        ],
        &env,
    );
    assert_eq!(both.code, Some(2), "{}", both.report());

    let big = fx.ws.join("big.md");
    std::fs::write(&big, vec![b'x'; 1024 * 1024 + 1]).expect("oversized result");
    let oversized = cli(
        &fx,
        &[
            "task",
            "complete",
            "no-such-task",
            "--result-file",
            &path_text(&big),
        ],
        &env,
    );
    assert_eq!(oversized.code, Some(1), "{}", oversized.report());
    assert!(
        oversized
            .stderr
            .contains("result file is too large (1048577 bytes; the limit is 1048576 bytes)"),
        "{}",
        oversized.stderr
    );
}

#[test]
fn task_complete_reports_the_fourth_failed_attempt_as_dropped() {
    let fx = Fixture::new("task-dropped");
    build_chain(&fx);
    let (bundle, knowledge) = bundle(&fx);
    let mut task = queued_task(&bundle, "compass-synthesize", "lib");
    let env = [
        ("CAIRN_KNOWLEDGE", knowledge.as_str()),
        ("CAIRN_DB", fx.db.as_str()),
    ];
    let rejected = fx.ws.join("rejected.md");
    std::fs::write(&rejected, "See `no/such/file.py`.\n").expect("result");
    let rejected = path_text(&rejected);

    let mut dropped = None;
    for attempt in 1..=4 {
        let claimed = cli(&fx, &["task", "claim", &task.id, "--as", "tester"], &env);
        assert!(claimed.ok(), "attempt {attempt}: {}", claimed.report());
        let completed = cli(
            &fx,
            &[
                "task",
                "complete",
                &task.id,
                "--result-file",
                &rejected,
                "--as",
                "tester",
            ],
            &env,
        );
        if attempt < 4 {
            assert!(completed.ok(), "attempt {attempt}: {}", completed.report());
            assert_eq!(task.attempt, attempt as i64);
            let bundle = cairn_query::tools_km::Bundle::new(&bundle);
            let pending: Vec<_> =
                cairn_query::tasks::list_tasks(&bundle, Some("pending"), None, Some("compass-"))
                    .expect("tasks");
            assert_eq!(pending.len(), 1, "attempt {attempt} spawns one revise task");
            task = pending.into_iter().next().expect("revise task");
        } else {
            dropped = Some(completed);
        }
    }
    let dropped = dropped.expect("the fourth attempt");
    assert_eq!(dropped.code, Some(1), "{}", dropped.report());
    assert!(
        dropped.stderr.contains(&format!(
            "Task {} dropped after 4 failed attempts.",
            task.id
        )),
        "{}",
        dropped.stderr
    );
}

// --- wiki --------------------------------------------------------------------

/// Write `_wiki/manifest.json` with `pages` under `bundle`.
fn seed_manifest(bundle: &Path, pages: serde_json::Value) {
    std::fs::create_dir_all(bundle.join("_wiki")).expect("manifest dir");
    std::fs::write(
        bundle.join("_wiki/manifest.json"),
        serde_json::json!({"schema": "cairn-wiki-manifest-3", "pages": pages}).to_string(),
    )
    .expect("manifest");
}

/// A promoted page at `wiki/pages/<repo>/<id>.md`.
fn seed_page(bundle: &Path, repo: &str, id: &str, body: &str) -> PathBuf {
    let path = bundle
        .join("wiki/pages")
        .join(repo)
        .join(format!("{id}.md"));
    seed_concept(
        &path,
        &format!("type: Wiki-Article\ntitle: 'Wiki: {id}'\n"),
        body,
    );
    path
}

#[test]
fn docs_scope_matches_every_query_token_over_promoted_pages() {
    let fx = Fixture::new("docs-pages");
    fx.build();
    let (bundle, knowledge) = bundle(&fx);
    seed_page(
        &bundle,
        "cairn",
        "pay",
        "Reversal of a duplicated webhook delivery.\n",
    );
    seed_page(&bundle, "cairn", "other", "Unrelated text.\n");
    seed_concept(
        &bundle.join("memory/tribal/note.md"),
        "type: TribalMemory\ntitle: webhook reversal note\n",
        "Notes on the webhook reversal.\n",
    );
    let env = [("CAIRN_KNOWLEDGE", knowledge.as_str())];
    let search = |query: &str| {
        let out = cli(
            &fx,
            &["search", query, "--scope", "docs", "--json", "--db", &fx.db],
            &env,
        );
        let doc: serde_json::Value = serde_json::from_str(&out.stdout)
            .unwrap_or_else(|e| panic!("{query}: search JSON ({e}): {}", out.report()));
        let ids: Vec<String> = doc["hits"]
            .as_array()
            .expect("hits array")
            .iter()
            .map(|hit| hit["id"].as_str().expect("hit id").to_string())
            .collect();
        (out, ids)
    };

    let (found, ids) = search("webhook REVERSAL");
    assert!(found.ok(), "{}", found.report());
    assert_eq!(
        ids,
        ["wiki:wiki/pages/cairn/pay"],
        "every token must occur, in any order and case: {}",
        found.stdout
    );
    let (none, ids) = search("webhook absent");
    assert_eq!(none.code, Some(1), "{}", none.report());
    assert!(ids.is_empty(), "{ids:?}");
}

#[test]
fn wiki_generate_rejects_a_non_positive_page_cap_and_names_an_unknown_repo() {
    let fx = Fixture::new("wiki-plan");
    build_chain(&fx);
    let (bundle, knowledge) = bundle(&fx);
    let env = [("CAIRN_KNOWLEDGE", knowledge.as_str())];
    for bad in ["0", "-2"] {
        let flag = format!("--pages={bad}");
        let out = cli(
            &fx,
            &["wiki", "generate", "--llm", &flag, "--db", &fx.db],
            &env,
        );
        assert_eq!(out.code, Some(2), "{bad}: {}", out.report());
    }
    for extra in [&[][..], &["--dry-run"][..]] {
        let mut args: Vec<&str> =
            vec!["wiki", "generate", "--repo", "no-such-repo", "--db", &fx.db];
        args.extend_from_slice(extra);
        let out = cli(&fx, &args, &env);
        assert_eq!(out.code, Some(1), "{extra:?}: {}", out.report());
        assert!(
            out.stderr
                .contains("no indexed files for repo 'no-such-repo'; run 'cairn build' first"),
            "{}",
            out.stderr
        );
        assert!(
            !bundle.join("reports").exists(),
            "an unknown repo writes no report: {}",
            out.report()
        );
    }
}

#[test]
fn wiki_generate_skips_an_unindexed_discovered_repo() {
    let fx = Fixture::new("wiki-skip");
    build_chain(&fx);
    let (_, knowledge) = bundle(&fx);
    rusqlite::Connection::open(&fx.db)
        .expect("store")
        .execute(
            "INSERT INTO repos (id, name, path) VALUES ('ghost', 'ghost', '/ghost')",
            [],
        )
        .expect("ghost repo");
    let env = [("CAIRN_KNOWLEDGE", knowledge.as_str())];

    let report = cli(&fx, &["wiki", "generate", "--db", &fx.db], &env);
    assert!(report.ok(), "{}", report.report());
    assert!(
        report
            .stderr
            .contains("Skipping repo 'ghost': no indexed files for repo 'ghost'"),
        "{}",
        report.stderr
    );
    assert!(
        report.stdout.contains("Generated 1 wiki concepts."),
        "{}",
        report.stdout
    );

    let planned = cli(
        &fx,
        &["wiki", "generate", "--llm", "--dry-run", "--db", &fx.db],
        &env,
    );
    assert!(planned.ok(), "{}", planned.report());
    assert!(
        planned.stderr.contains("Skipping repo 'ghost':"),
        "{}",
        planned.stderr
    );
    assert!(
        planned
            .stdout
            .contains("--- repo (dry-run; nothing queued) ---")
            && planned.stdout.contains("wiki page(s); queued nothing.")
            && !planned.stdout.contains("--- ghost "),
        "the indexed repo is planned without the empty one: {}",
        planned.stdout
    );

    let explicit = cli(
        &fx,
        &["wiki", "generate", "--repo", "ghost", "--db", &fx.db],
        &env,
    );
    assert_eq!(explicit.code, Some(1), "{}", explicit.report());
}

#[test]
fn wiki_status_totals_count_a_stale_promoted_page() {
    let fx = Fixture::new("wiki-totals");
    let (bundle, knowledge) = bundle(&fx);
    seed_manifest(
        &bundle,
        serde_json::json!({"cairn/overview": {"queue_attempts": 2, "task_id": "stale"}}),
    );
    seed_page(&bundle, "cairn", "overview", "Overview.\n");
    seed_concept(
        &bundle.join("_tasks/stale.md"),
        "type: Task\ntitle: 'wiki-page: cairn/overview'\nresource: cairn/overview\nstatus: done\ntask_kind: wiki-page\nattempt: 2\n",
        "# Task: wiki-page\n",
    );
    seed_concept(
        &bundle.join("_tasks/stale.result.md"),
        "type: Task-Result\ntitle: Result for stale\n",
        "Rejected body.\n",
    );

    let out = cli(
        &fx,
        &["wiki", "status"],
        &[("CAIRN_KNOWLEDGE", knowledge.as_str())],
    );
    assert!(out.ok(), "{}", out.report());
    assert!(
        out.stdout
            .contains("promoted (stale: last regeneration failed)"),
        "{}",
        out.stdout
    );
    let totals = out
        .stdout
        .lines()
        .find(|line| line.starts_with("Wiki pages:"))
        .expect("totals line");
    assert!(
        totals.contains("Wiki pages: 1 ") && totals.contains(" promoted=1 "),
        "a stale promoted page counts under promoted: {totals}"
    );
    let counted: usize = [
        "planned",
        "queued",
        "in-progress",
        "promoted",
        "failed",
        "dropped",
    ]
    .iter()
    .filter_map(|state| {
        totals
            .split_whitespace()
            .find_map(|word| word.strip_prefix(&format!("{state}=")))
    })
    .map(|value| value.parse::<usize>().expect("count"))
    .sum();
    assert_eq!(
        counted, 1,
        "the six state totals sum to the page count: {totals}"
    );
}

#[test]
fn wiki_retry_does_not_report_capped_failed_pages_as_absent() {
    let fx = Fixture::new("wiki-retry");
    let (bundle, knowledge) = bundle(&fx);
    seed_manifest(
        &bundle,
        serde_json::json!({"cairn/dead": {"queue_attempts": 3, "task_id": "dead"}}),
    );
    seed_concept(
        &bundle.join("_tasks/dead.md"),
        "type: Task\ntitle: 'wiki-page: cairn/dead'\nresource: cairn/dead\nstatus: done\ntask_kind: wiki-page\n",
        "# Task: wiki-page\n",
    );
    seed_concept(
        &bundle.join("_tasks/dead.result.md"),
        "type: Task-Result\ntitle: Result for dead\n",
        "Rejected body.\n",
    );

    let out = cli(
        &fx,
        &["wiki", "retry"],
        &[("CAIRN_KNOWLEDGE", knowledge.as_str())],
    );
    assert!(out.ok(), "{}", out.report());
    assert!(
        out.stdout
            .contains("Not retried (queue_attempts cap reached): cairn/dead — stays failed"),
        "{}",
        out.stdout
    );
    assert!(
        !out.stdout.contains("no failed wiki pages"),
        "capped pages are failed pages: {}",
        out.stdout
    );
    assert!(!out.stdout.contains("Re-queued"), "{}", out.stdout);
}

#[test]
fn wiki_export_refuses_a_page_key_that_escapes_the_directory() {
    let fx = Fixture::new("wiki-escape");
    let (bundle, knowledge) = bundle(&fx);
    let page = seed_page(&bundle, "cairn", "overview", "Overview.\n");
    seed_manifest(
        &bundle,
        serde_json::json!({"cairn/newdir/../../../../wiki/pages/cairn/overview": {"queue_attempts": 1}}),
    );
    let out_dir = fx.ws.join("export");
    std::fs::create_dir_all(&out_dir).expect("export dir");

    let out = cli(
        &fx,
        &["wiki", "export", "--dir", &path_text(&out_dir)],
        &[("CAIRN_KNOWLEDGE", knowledge.as_str())],
    );
    assert!(out.ok(), "{}", out.report());
    assert!(
        out.stderr
            .contains("page key escapes the export directory."),
        "{}",
        out.stderr
    );
    assert!(page.exists(), "the live page is untouched");
    assert!(
        !fx.ws.join("wiki/pages/cairn/overview.md").exists(),
        "nothing is written outside the export directory"
    );
    assert_eq!(
        std::fs::read_dir(&out_dir).expect("export dir").count(),
        0,
        "the escaping page is not exported"
    );
}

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
        found.stdout.contains("1. [code] function entry"),
        "{}",
        found.stdout
    );
    assert!(
        found.stdout.contains("Note: Terms used: kickoff = entry."),
        "{}",
        found.stdout
    );

    assert_eq!(run(&["term", "remove", "kickoff"], &[]).code, Some(0));
    unmapped(run(&story, &[]));
}
