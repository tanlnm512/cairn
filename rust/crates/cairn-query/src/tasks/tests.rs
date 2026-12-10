use std::time::SystemTime;

use rusqlite::Connection;
use yaml_rust2::Yaml;
use yaml_rust2::yaml::Hash;

use crate::tools_km::{Bundle, Concept, iso_utc_now};

use super::complete::{
    MAX_REVISE_CYCLES, complete_task, create_revise_child, drop_task, find_sources_heading,
    parse_sources_footer,
};
use super::index_rebuild::rebuild_knowledge_index;
use super::queue::{
    claim_marker_path, claim_task, create_task, list_tasks, result_critic_status,
    try_remove_stale_marker, update_task,
};
use super::record::{
    TASK_DIR, Task, concept_to_task, get_task, new_task_id, read_result, set_ext, task_to_concept,
    yaml_display, ys,
};
use super::specs_doclink::{hash_str, normalize_relationships, output_spec, queue_doc_link_tasks};

fn scratch_bundle(tag: &str) -> (tempfile::TempDir, Bundle) {
    let dir = tempfile::Builder::new()
        .prefix(&format!("cairn-tasks-{tag}-"))
        .tempdir()
        .expect("bundle dir");
    let bundle = Bundle::new(dir.path().to_path_buf());
    (dir, bundle)
}

fn seeded_conn() -> Connection {
    let conn = Connection::open_in_memory().expect("mem db");
    conn.execute_batch(
        "CREATE TABLE repos (id INTEGER PRIMARY KEY, name TEXT, path TEXT);
             CREATE TABLE files (id INTEGER PRIMARY KEY, repo_id INTEGER, path TEXT, language TEXT);
             CREATE TABLE symbols (id INTEGER PRIMARY KEY, file_id INTEGER, name TEXT, kind TEXT, qualified_name TEXT, line_start INTEGER, line_end INTEGER);
             CREATE TABLE knowledge_edges (doc_id TEXT NOT NULL, related_id TEXT NOT NULL, relation TEXT NOT NULL, kind TEXT NOT NULL, provenance TEXT, created_at REAL, PRIMARY KEY (doc_id, related_id, relation, kind));
             CREATE TABLE knowledge_doc_refs (doc_id TEXT NOT NULL, ref TEXT NOT NULL, ref_kind TEXT NOT NULL, verified INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (doc_id, ref, ref_kind));
             INSERT INTO repos (id, name, path) VALUES (1, 'r1', '/tmp/r1');
             INSERT INTO files (id, repo_id, path, language) VALUES (1, 1, '/tmp/r1/src/graph/queries.py', 'python');
             INSERT INTO symbols (id, file_id, name, kind, qualified_name, line_start, line_end) VALUES (1, 1, 'queries', 'module', 'queries', 1, 100);",
    )
    .expect("schema");
    conn
}

fn facts(pairs: &[(&str, Yaml)]) -> Hash {
    let mut h = Hash::new();
    for (k, v) in pairs {
        h.insert(ys(*k), v.clone());
    }
    h
}

#[test]
fn claim_sets_in_progress_and_marker_roundtrip() {
    let (_bundle_dir, bundle) = scratch_bundle("claim");
    // A doc-link completion whose result proposes no edges is held
    // pre-critic: the task stays in-progress with its claim marker.
    let task = create_task(
        &bundle,
        "doc-link",
        "cairn/overview",
        facts(&[(
            "members",
            Yaml::Array(vec![ys("knowledge/a"), ys("knowledge/b")]),
        )]),
        0,
    )
    .expect("create");
    assert_eq!(task.status, "pending");
    let claimed = claim_task(&bundle, &task.id, "agent")
        .expect("claim")
        .expect("claimed");
    assert_eq!(claimed.status, "in-progress");
    assert_eq!(claimed.assigned_to, "agent");
    let reread = get_task(&bundle, &task.id).expect("read").expect("found");
    assert_eq!(reread.status, "in-progress");
    assert!(!reread.claimed_at.is_empty());
    // re-claim of an in-progress task is refused while the claim is fresh
    assert!(
        claim_task(&bundle, &task.id, "other")
            .expect("claim")
            .is_none()
    );
}

#[test]
fn escaping_task_id_is_not_found_and_writes_nowhere() {
    let (_bundle_dir, bundle) = scratch_bundle("escape");
    assert!(get_task(&bundle, "../outside").expect("read").is_none());
    assert!(
        claim_task(&bundle, "../../outside", "")
            .expect("claim")
            .is_none()
    );
    let outcome = drop_task(&bundle, "../outside", None, true).expect("drop");
    assert!(!outcome.dropped);
    assert_eq!(outcome.errors, vec!["task not found"]);
}

#[test]
fn every_task_result_is_stored_scrubbed() {
    let (_bundle_dir, bundle) = scratch_bundle("scrub");
    let task = create_task(&bundle, "wiki-catalog", "cairn", facts(&[]), 0).expect("create");
    claim_task(&bundle, &task.id, "agent")
        .expect("claim")
        .expect("claimed");
    let fake_key = ["AKIA", "ABCDEFGHIJKLMNOP1234"].concat();
    let notes = format!("catalog notes quoting a leak: api_key = {fake_key}\n\n## Sources\n- none");
    let outcome =
        complete_task(&bundle, &task.id, &notes, None, Some("agent"), None).expect("complete");
    assert!(
        !outcome.refused && !outcome.revised && !outcome.dropped,
        "outcome: {outcome:?}"
    );
    let stored = bundle
        .read_concept(&task.result_concept_id())
        .expect("result concept");
    assert!(
        stored.body.contains("[REDACTED_SECRET]"),
        "secret must not survive storage: {}",
        stored.body
    );
    assert!(!stored.body.contains(&fake_key[..20]));
}

#[test]
fn critic_failure_leaves_the_task_reclaimable() {
    let (_bundle_dir, bundle) = scratch_bundle("reclaim");
    // A doc-link completion proposing no edges is held pre-critic: the
    // task stays in-progress with its marker.
    let task = create_task(
        &bundle,
        "doc-link",
        "cairn/overview",
        facts(&[(
            "members",
            Yaml::Array(vec![ys("knowledge/a"), ys("knowledge/b")]),
        )]),
        0,
    )
    .expect("create");
    claim_task(&bundle, &task.id, "agent")
        .expect("claim")
        .expect("claimed");
    let conn = seeded_conn();
    let outcome = complete_task(
        &bundle,
        &task.id,
        "not an edge line",
        Some(&conn),
        Some("agent"),
        None,
    )
    .expect("complete");
    assert!(!outcome.refused && !outcome.dropped, "outcome: {outcome:?}");
    let reread = get_task(&bundle, &task.id).expect("read").expect("found");
    assert_eq!(reread.status, "in-progress");
    // Fresh claim is refused; a stale claim is reclaimable with no marker.
    assert!(
        claim_task(&bundle, &task.id, "other")
            .expect("claim")
            .is_none()
    );
    // Age the claim past the stale window by rewriting claimed_at, and
    // drop the marker (the marker-less state a reclaim must survive).
    {
        let _lock = bundle.lock().expect("lock");
        let mut aged = reread.clone();
        aged.claimed_at = "2020-01-01T00:00:00Z".to_string();
        let mut concept = task_to_concept(&aged);
        bundle.write_concept(&mut concept).expect("age");
    }
    if let Some(marker) = claim_marker_path(&bundle, &task.id) {
        let _ = std::fs::remove_file(&marker);
    }
    let reclaimed = claim_task(&bundle, &task.id, "other")
        .expect("reclaim")
        .expect("reclaimed after staleness");
    assert_eq!(reclaimed.assigned_to, "other");
}

/// A revise-child creation failure after the done transition carries the
/// post-transition label; a pre-transition lock failure does not.
#[test]
fn revise_child_failures_are_labeled_post_transition() {
    let (_bundle_dir, bundle) = scratch_bundle("post-transition");
    let task = create_task(&bundle, "memory-decision", "m", facts(&[]), 0).expect("create");
    claim_task(&bundle, &task.id, "agent")
        .expect("claim")
        .expect("claimed");
    // A dead bundle lock file makes any further create_task fail.
    let lock = bundle.root.join(".okf.lock");
    std::fs::remove_file(&lock).expect("lock file exists after the first lock");
    std::fs::create_dir(&lock).expect("lock path becomes a directory");
    let err = create_revise_child(&bundle, &task, &task.id, &["e".to_string()])
        .expect_err("create must fail against a dead lock");
    assert!(
        err.0
            .starts_with("task updated, but result could not be stored: "),
        "post-transition failures must be labeled: {}",
        err.0
    );
    // A pre-transition lock failure (task unchanged) stays unlabeled.
    let pre = complete_task(
        &bundle,
        &task.id,
        "",
        Some(&seeded_conn()),
        Some("agent"),
        None,
    )
    .expect("complete returns a held outcome");
    let message = pre.errors.join(" ");
    assert!(
        message.contains("critic execution failed: ")
            && !message.contains("task updated, but result could not be stored: "),
        "pre-transition failures must stay unlabeled: {message}"
    );
    let reread = get_task(&bundle, &task.id).expect("read").expect("found");
    assert_eq!(reread.status, "in-progress", "the task must be unchanged");
}

#[test]
fn drop_by_a_non_owner_is_refused() {
    let (_bundle_dir, bundle) = scratch_bundle("drop-owner");
    let task = create_task(&bundle, "compass-synthesize", "m", facts(&[]), 0).expect("create");
    claim_task(&bundle, &task.id, "owner")
        .expect("claim")
        .expect("claimed");
    let refused = drop_task(&bundle, &task.id, Some("intruder"), false).expect("drop");
    assert!(!refused.dropped, "{refused:?}");
    assert!(
        refused.errors.join(" ").contains("claimed by 'owner'"),
        "{refused:?}"
    );
    // The claimant drops it; --force overrides for anyone.
    assert!(
        drop_task(&bundle, &task.id, Some("owner"), false)
            .expect("drop owner")
            .dropped
    );
    let task2 = create_task(&bundle, "compass-synthesize", "m2", facts(&[]), 0).expect("create2");
    claim_task(&bundle, &task2.id, "owner")
        .expect("claim2")
        .expect("claimed2");
    assert!(
        drop_task(&bundle, &task2.id, Some("operator"), true)
            .expect("force drop")
            .dropped
    );
}

#[test]
fn result_critic_status_defaults_only_on_an_unreadable_result() {
    let (_bundle_dir, bundle) = scratch_bundle("critic-status");
    // A stored result without a critic verdict is None, not the default.
    let mut result = Concept {
        type_: "Task-Result".into(),
        title: Some("Result for t1".into()),
        body: "body\n".into(),
        concept_id: format!("{TASK_DIR}/t1.result"),
        ..Default::default()
    };
    bundle.write_concept(&mut result).expect("result");
    assert_eq!(result_critic_status(&bundle, "t1", Some("failed")), None);
    // An unreadable result falls back to the default.
    assert_eq!(
        result_critic_status(&bundle, "no-such-task", Some("failed")),
        Some("failed".to_string())
    );
    // A recorded verdict wins.
    result.extensions = vec![("critic_status".into(), ys("passed"))];
    bundle.write_concept(&mut result).expect("rewrite");
    assert_eq!(
        result_critic_status(&bundle, "t1", Some("failed")),
        Some("passed".to_string())
    );
}

#[test]
fn list_filters_by_status_and_kind_prefix() {
    let (_bundle_dir, bundle) = scratch_bundle("list");
    create_task(
        &bundle,
        "wiki-page",
        "cairn/a",
        facts(&[("repo", ys("cairn"))]),
        0,
    )
    .expect("t1");
    let t2 = create_task(&bundle, "wiki-catalog", "cairn", Hash::new(), 0).expect("t2");
    {
        let mut done = task_to_concept(&Task {
            status: "done".into(),
            ..concept_to_task(&bundle.read_concept(&t2.concept_id()).expect("concept"))
        });
        bundle.write_concept(&mut done).expect("write");
    }
    let pending = list_tasks(&bundle, Some("pending"), None, None).expect("list");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].task_kind, "wiki-page");
    let wiki = list_tasks(&bundle, None, None, Some("wiki-")).expect("list");
    assert_eq!(wiki.len(), 2);
    let catalog = list_tasks(&bundle, None, Some("wiki-catalog"), None).expect("list");
    assert_eq!(catalog.len(), 1);
}

#[test]
fn complete_refuses_pending_and_ownership_mismatch() {
    let (_bundle_dir, bundle) = scratch_bundle("refuse");
    let conn = seeded_conn();
    let task = create_task(
        &bundle,
        "wiki-page",
        "cairn/a",
        facts(&[("repo", ys("cairn"))]),
        0,
    )
    .expect("create");
    let outcome =
        complete_task(&bundle, &task.id, "body", Some(&conn), None, None).expect("complete");
    assert!(outcome.refused);
    assert_eq!(outcome.errors, vec!["task not in-progress or not found"]);

    claim_task(&bundle, &task.id, "alice")
        .expect("claim")
        .expect("ok");
    let outcome =
        complete_task(&bundle, &task.id, "body", Some(&conn), Some("bob"), None).expect("complete");
    assert!(outcome.refused);
    assert!(outcome.errors[0].starts_with("ownership mismatch: task owned by 'alice'"));
    let outcome = complete_task(&bundle, &task.id, "body", Some(&conn), Some("alice"), None)
        .expect("complete");
    assert!(!outcome.refused);
}

#[test]
fn complete_compass_pass_promotes_and_fail_spawns_revise() {
    let (_bundle_dir, bundle) = scratch_bundle("critic");
    let conn = seeded_conn();
    let task = create_task(
        &bundle,
        "compass-synthesize",
        "src/graph",
        facts(&[("key_files", Yaml::Array(vec![ys("src/graph/queries.py")]))]),
        0,
    )
    .expect("create");
    claim_task(&bundle, &task.id, "")
        .expect("claim")
        .expect("ok");
    let passing = "# What Does This Module Do?\nSee `src/graph/queries.py`.\n\
         # Common Modification Patterns\n...\n# Build-Failure Patterns\n...\n\
         # Cross-Module Dependencies\n...\n# Tribal Knowledge\n...\n";
    let outcome = complete_task(&bundle, &task.id, passing, Some(&conn), None, None).expect("c1");
    assert!(
        outcome.promoted,
        "expected promotion, errors: {:?}",
        outcome.errors
    );
    assert!(
        bundle
            .read_concept("compass/src-graph")
            .expect("promoted")
            .body
            .contains(passing.trim())
    );

    let t2 = create_task(
        &bundle,
        "compass-synthesize",
        "src/other",
        facts(&[("key_files", Yaml::Array(vec![ys("src/graph/queries.py")]))]),
        0,
    )
    .expect("create2");
    claim_task(&bundle, &t2.id, "")
        .expect("claim2")
        .expect("ok");
    let outcome = complete_task(
        &bundle,
        &t2.id,
        "See `no/such/file.py`.",
        Some(&conn),
        None,
        None,
    )
    .expect("c2");
    assert!(outcome.revised);
    assert!(outcome.errors.iter().any(|e| e.contains("no/such/file.py")));
    let revise =
        list_tasks(&bundle, Some("pending"), None, Some("compass-revise")).expect("revise");
    assert_eq!(revise.len(), 1);
    assert_eq!(
        concept_to_task(&bundle.read_concept(&revise[0].concept_id()).expect("r"))
            .fact_str("parent_task_id"),
        t2.id
    );

    let t3 = create_task(
        &bundle,
        "compass-synthesize",
        "src/notes",
        facts(&[("key_files", Yaml::Array(vec![ys("src/graph/queries.py")]))]),
        0,
    )
    .expect("create3");
    claim_task(&bundle, &t3.id, "")
        .expect("claim3")
        .expect("ok");
    let result = format!("{passing}\n## Notes\n- see `no/such/file.py`\n");
    let outcome = complete_task(&bundle, &t3.id, &result, Some(&conn), None, None).expect("c3");
    assert!(outcome.revised, "Notes must be checked: {outcome:?}");
    assert!(!outcome.promoted);
}

#[test]
fn memory_extract_completion_passes_the_critic() {
    let (_bundle_dir, bundle) = scratch_bundle("memextract");
    let conn = seeded_conn();
    let task = create_task(
        &bundle,
        "memory-extract",
        "session-s1",
        facts(&[("session_id", ys("s1"))]),
        0,
    )
    .expect("create");
    claim_task(&bundle, &task.id, "")
        .expect("claim")
        .expect("ok");
    let result = "{\"type\":\"decision\",\"title\":\"Reindex before embedding\",\
         \"body\":\"Reindex first, then embed the new symbols.\",\"confidence\":0.8}\n";
    let outcome =
        complete_task(&bundle, &task.id, result, Some(&conn), None, None).expect("complete");
    assert!(!outcome.revised, "errors: {:?}", outcome.errors);
    assert!(!outcome.dropped);
    assert!(!outcome.promoted);
    assert_eq!(
        get_task(&bundle, &task.id).expect("g").expect("t").status,
        "done"
    );

    let t2 = create_task(
        &bundle,
        "memory-extract",
        "session-s2",
        facts(&[("session_id", ys("s2"))]),
        0,
    )
    .expect("create2");
    claim_task(&bundle, &t2.id, "")
        .expect("claim2")
        .expect("ok");
    let outcome = complete_task(&bundle, &t2.id, "  \n", Some(&conn), None, None).expect("c2");
    assert!(outcome.revised);
    assert!(outcome.errors.iter().any(|e| e.contains("empty result")));
}

#[test]
fn exhausted_chain_persists_failed_status() {
    let (_bundle_dir, bundle) = scratch_bundle("exhaust");
    let conn = seeded_conn();
    let task = create_task(
        &bundle,
        "compass-synthesize",
        "src/x",
        Hash::new(),
        MAX_REVISE_CYCLES,
    )
    .expect("create");
    claim_task(&bundle, &task.id, "")
        .expect("claim")
        .expect("ok");
    let outcome = complete_task(
        &bundle,
        &task.id,
        "See `no/such/file.py`.",
        Some(&conn),
        None,
        None,
    )
    .expect("c");
    assert!(outcome.dropped);
    assert!(!outcome.revised);
    assert_eq!(
        get_task(&bundle, &task.id).expect("g").expect("t").status,
        "failed"
    );
}

#[test]
fn drop_is_terminal_and_releases_the_marker() {
    let (_bundle_dir, bundle) = scratch_bundle("drop");
    let task = create_task(&bundle, "doc-link", "cairn", Hash::new(), 0).expect("create");
    claim_task(&bundle, &task.id, "")
        .expect("claim")
        .expect("ok");
    let outcome = drop_task(&bundle, &task.id, None, true).expect("drop");
    assert!(outcome.dropped);
    assert!(
        !bundle
            .root
            .join(format!("_tasks/{}.claim", task.id))
            .exists()
    );
    assert!(
        claim_task(&bundle, &task.id, "")
            .expect("reclaim")
            .is_none()
    );
    let again = drop_task(&bundle, &task.id, None, true).expect("drop2");
    assert!(!again.dropped);
    assert!(again.errors[0].starts_with("task is dropped"));
}

#[test]
fn wiki_page_completion_promotes_article_and_resolves_sources() {
    let (_bundle_dir, bundle) = scratch_bundle("wiki");
    let conn = seeded_conn();
    let task = create_task(
        &bundle,
        "wiki-page",
        "cairn/graph-layer",
        facts(&[("repo", ys("r1"))]),
        0,
    )
    .expect("create");
    claim_task(&bundle, &task.id, "")
        .expect("claim")
        .expect("ok");
    let result = "The graph layer.\n\n## Sources\n- `src/graph/queries.py`\n";
    let outcome = complete_task(&bundle, &task.id, result, Some(&conn), None, None).expect("c");
    assert!(outcome.promoted, "errors: {:?}", outcome.errors);
    let page = bundle
        .read_concept("wiki/pages/r1/graph-layer")
        .expect("page");
    assert_eq!(page.type_, "Wiki-Article");
    assert!(page.body.contains("The graph layer."));
    let Yaml::Array(sources) = page.ext("sources").expect("sources") else {
        panic!("sources array");
    };
    assert_eq!(sources.len(), 1);

    // a dead footer entry refuses promotion into a revise task; the
    // footer error is deduped against the body's own citation of the
    // same dead path, so the body error is the one reported
    let t2 = create_task(
        &bundle,
        "wiki-page",
        "cairn/bad",
        facts(&[("repo", ys("r1"))]),
        0,
    )
    .expect("t2");
    claim_task(&bundle, &t2.id, "").expect("c2").expect("ok");
    let result = "Bad page.\n\n## Sources\n- `no/such/file.py`\n";
    let outcome = complete_task(&bundle, &t2.id, result, Some(&conn), None, None).expect("c2");
    assert!(!outcome.promoted);
    assert!(
        outcome
            .errors
            .iter()
            .any(|e| e == "Hallucinated/unresolved file path: no/such/file.py")
    );
}

#[test]
fn doc_link_completion_gates_and_applies_edges() {
    let (_bundle_dir, bundle) = scratch_bundle("doclink");
    let conn = seeded_conn();
    // two member docs
    for id in ["knowledge/a", "knowledge/b"] {
        let mut concept = Concept {
            type_: "Knowledge-Doc".into(),
            title: Some(format!("doc {id}")),
            description: None,
            resource: None,
            tags: vec![],
            timestamp: Some(iso_utc_now()),
            generated_by: None,
            status: None,
            stale_after: None,
            concept_id: id.to_string(),
            body: format!("Body of {id}.\n"),
            extensions: vec![("doc_type".into(), ys("spec"))],
        };
        bundle.write_concept(&mut concept).expect("doc");
    }
    let members = Yaml::Array(vec![ys("knowledge/a"), ys("knowledge/b")]);
    let task = create_task(
        &bundle,
        "doc-link",
        "island",
        facts(&[("members", members)]),
        0,
    )
    .expect("t");
    claim_task(&bundle, &task.id, "")
        .expect("claim")
        .expect("ok");

    // invalid endpoints refuse with no writes
    let outcome = complete_task(
        &bundle,
        &task.id,
        "knowledge/a relates-to knowledge/missing",
        Some(&conn),
        None,
        None,
    )
    .expect("c1");
    assert!(!outcome.dropped);
    assert!(!outcome.refused);
    assert!(
        outcome
            .errors
            .iter()
            .any(|e| e.contains("unknown concept_id: 'knowledge/missing'"))
    );
    assert_eq!(
        get_task(&bundle, &task.id).expect("g").expect("t").status,
        "in-progress"
    );

    let outcome = complete_task(
        &bundle,
        &task.id,
        "knowledge/a relates-to knowledge/b",
        Some(&conn),
        None,
        None,
    )
    .expect("c2");
    assert!(outcome.promoted, "errors: {:?}", outcome.errors);
    let a = bundle.read_concept("knowledge/a").expect("a");
    let entries = normalize_relationships(a.ext("relates_to"));
    assert!(
        entries
            .iter()
            .any(|e| hash_str(e, "concept_id") == Some("knowledge/b")
                && hash_str(e, "kind") == Some("inferred"))
    );
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM knowledge_edges", [], |r| r.get(0))
        .expect("edges");
    assert!(count >= 2, "expected the applied edge in the index");
}

#[test]
fn yaml_display_renders_bare_strings_and_reprs() {
    assert_eq!(yaml_display(&ys("plain")), "plain");
    assert_eq!(yaml_display(&Yaml::Integer(3)), "3");
    assert_eq!(yaml_display(&Yaml::Boolean(true)), "True");
    assert_eq!(yaml_display(&Yaml::Null), "None");
    assert_eq!(
        yaml_display(&Yaml::Array(vec![ys("src/graph/queries.py")])),
        "['src/graph/queries.py']"
    );
}

#[test]
fn output_spec_table_and_fallbacks() {
    assert!(output_spec("compass-synthesize", &Hash::new()).starts_with("Write a 25-35 line"));
    assert_eq!(
        output_spec("unknown-kind", &Hash::new()),
        "Process per the cairn skill."
    );
    let mut f = Hash::new();
    f.insert(ys("diagrams"), Yaml::Boolean(true));
    assert!(
        output_spec("wiki-page-enrich", &f)
            .ends_with("Include Mermaid fenced code blocks for the key structures you describe.")
    );
    assert!(output_spec("doc-link", &Hash::new()).contains("<concept_id> <relation> <related_id>"));
}

#[test]
fn task_body_renders_the_expected_text() {
    let task = Task {
        id: "abc123".into(),
        task_kind: "wiki-page".into(),
        resource: "cairn/overview".into(),
        facts: facts(&[("repo", ys("cairn"))]),
        status: "pending".into(),
        attempt: 1,
        ..Default::default()
    };
    let body = task_to_concept(&task).body;
    let expected = "# Task: wiki-page\n\n\
**Resource:** `cairn/overview`  \n\
**Status:** pending  \n\
**Attempt:** 1/4\n\n\
## Facts (graph-grounded — do not invent beyond these)\n\
**repo:** cairn\n\n\
## Output spec\n\
Write an architectural wiki article in markdown for the page described in the facts. Only reference files/symbols from the facts (the seeds); never reference anything outside the graph. Use backticks for code. End the article with a `## Sources` footer listing the files you cited.\n\
\nWrite your result, then run: `cairn task complete abc123`\n";
    assert_eq!(body, expected);
}

#[test]
fn mid_completion_failure_holds_the_task_re_completable() {
    let (_bundle_dir, bundle) = scratch_bundle("held");
    let conn = seeded_conn();
    let task = create_task(
        &bundle,
        "wiki-page-enrich",
        "cairn/ghost",
        facts(&[("repo", ys("r1"))]),
        0,
    )
    .expect("create");
    claim_task(&bundle, &task.id, "")
        .expect("claim")
        .expect("ok");
    let result = "More content.\n\n## Sources\n- `src/graph/queries.py`\n";
    let outcome = complete_task(&bundle, &task.id, result, Some(&conn), None, None)
        .expect("held outcome, not an error");
    assert_eq!(outcome.errors.len(), 1, "{:?}", outcome.errors);
    assert!(
        outcome.errors[0].starts_with("critic execution failed: ")
            && outcome.errors[0].len() > "critic execution failed: ".len(),
        "expected underlying error detail: {:?}",
        outcome.errors
    );
    assert!(!outcome.promoted && !outcome.revised && !outcome.dropped && !outcome.refused);
    assert_eq!(
        get_task(&bundle, &task.id).expect("g").expect("t").status,
        "in-progress"
    );
}

#[test]
fn future_dated_marker_mtime_reads_as_fresh() {
    let dir = tempfile::Builder::new()
        .prefix("cairn-stale-")
        .tempdir()
        .expect("dir");
    let marker = dir.path().join("t.claim");
    std::fs::write(&marker, "").expect("marker");
    // clock skew: mtime one day in the future must not read as stale
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(&marker)
        .expect("open");
    file.set_modified(SystemTime::now() + std::time::Duration::from_secs(24 * 60 * 60))
        .expect("set mtime");
    assert!(!try_remove_stale_marker(&marker));
    assert!(marker.exists());
}

#[test]
fn flow_string_relationship_entries_expand() {
    let raw = ys("['knowledge/a','knowledge/b']");
    let entries = normalize_relationships(Some(&raw));
    let ids: Vec<&str> = entries
        .iter()
        .filter_map(|e| hash_str(e, "concept_id"))
        .collect();
    assert_eq!(ids, vec!["knowledge/a", "knowledge/b"]);
}

#[test]
fn task_ids_use_full_48_bit_entropy() {
    let ids: Vec<String> = (0..32).map(|_| new_task_id()).collect();
    for id in &ids {
        assert_eq!(id.len(), 12, "expected 12 hex chars: {id}");
        assert!(id.chars().all(|c| c.is_ascii_hexdigit()), "non-hex: {id}");
    }
    assert!(
        ids.iter().any(|id| !id.starts_with("0000")),
        "top 16 bits must not always be zero: {ids:?}"
    );
}

#[test]
fn wiki_page_rejects_empty_or_fenced_sources_footer() {
    let (_bundle_dir, bundle) = scratch_bundle("sources-gate");
    let conn = seeded_conn();

    let t1 = create_task(
        &bundle,
        "wiki-page",
        "r1/bare",
        facts(&[("repo", ys("r1"))]),
        0,
    )
    .expect("t1");
    claim_task(&bundle, &t1.id, "agent")
        .expect("claim1")
        .expect("ok");
    let bare = "# Overview\n\nProse.\n\n## Sources\n";
    let o1 =
        complete_task(&bundle, &t1.id, bare, Some(&conn), Some("agent"), None).expect("complete1");
    assert!(!o1.promoted, "bare Sources footer must not promote: {o1:?}");
    assert!(o1.revised, "expected revise child: {o1:?}");
    assert!(!o1.errors.is_empty(), "expected footer error: {o1:?}");

    let t2 = create_task(
        &bundle,
        "wiki-page",
        "r1/fenced",
        facts(&[("repo", ys("r1"))]),
        0,
    )
    .expect("t2");
    claim_task(&bundle, &t2.id, "agent")
        .expect("claim2")
        .expect("ok");
    let fenced = "# Overview\n\n```markdown\n## Sources\n- `src/graph/queries.py`\n```\n";
    let o2 = complete_task(&bundle, &t2.id, fenced, Some(&conn), Some("agent"), None)
        .expect("complete2");
    assert!(
        !o2.promoted,
        "fenced Sources heading must not promote: {o2:?}"
    );
    assert!(o2.revised, "expected revise child: {o2:?}");
}

#[test]
fn losing_completer_does_not_clobber_stored_result() {
    let (_bundle_dir, bundle) = scratch_bundle("result-race");
    let task = create_task(&bundle, "wiki-catalog", "r1", facts(&[]), 0).expect("create");
    claim_task(&bundle, &task.id, "")
        .expect("claim")
        .expect("ok");

    let mut winner = Concept {
        type_: "Task-Result".into(),
        title: Some(format!("Result for {}", task.id)),
        concept_id: task.result_concept_id(),
        body: "winner body\n".into(),
        ..Default::default()
    };
    bundle.write_concept(&mut winner).expect("winner result");

    let lock = bundle.lock().expect("hold lock");
    let bundle_dir = bundle.root.clone();
    let tid = task.id.clone();
    let handle = std::thread::spawn(move || {
        let b = Bundle::new(bundle_dir);
        complete_task(&b, &tid, "loser body", None, None, None).expect("loser complete")
    });

    // Give the racing thread time to reach the lock boundary before the
    // winner commits the terminal transition.
    std::thread::sleep(std::time::Duration::from_millis(80));
    let mut finished = task.clone();
    finished.status = "done".into();
    let mut concept = task_to_concept(&finished);
    bundle.write_concept(&mut concept).expect("winner done");
    drop(lock);

    let loser_outcome = handle.join().expect("join");
    assert!(
        loser_outcome.refused,
        "loser must be refused: {loser_outcome:?}"
    );
    let stored = read_result(&bundle, &task.id).expect("stored result");
    assert!(
        stored.contains("winner body"),
        "loser overwrote winner result: {stored:?}"
    );

    // Ownership change while waiting on the lock must also be refused.
    let t2 = create_task(&bundle, "wiki-catalog", "r1", facts(&[]), 0).expect("t2");
    claim_task(&bundle, &t2.id, "alice")
        .expect("claim2")
        .expect("ok");
    let lock2 = bundle.lock().expect("hold lock2");
    let bundle_dir2 = bundle.root.clone();
    let tid2 = t2.id.clone();
    let h2 = std::thread::spawn(move || {
        let b = Bundle::new(bundle_dir2);
        complete_task(&b, &tid2, "alice result", None, Some("alice"), None).expect("alice complete")
    });
    std::thread::sleep(std::time::Duration::from_millis(80));
    update_task(&bundle, &t2.id, |t| t.assigned_to = "bob".into()).expect("reassign");
    drop(lock2);
    let o2 = h2.join().expect("join2");
    assert!(
        o2.refused,
        "reassigned task must refuse prior owner: {o2:?}"
    );
    assert!(
        read_result(&bundle, &t2.id).is_none(),
        "refused owner must not write result"
    );
}

#[test]
fn revise_chain_allows_three_revise_cycles_before_failing() {
    let (_bundle_dir, bundle) = scratch_bundle("revise-bound");
    let conn = seeded_conn();
    let mut current =
        create_task(&bundle, "compass-synthesize", "src/x", Hash::new(), 0).expect("create");
    for attempt in 1..=MAX_REVISE_CYCLES {
        assert_eq!(current.attempt, attempt);
        claim_task(&bundle, &current.id, "agent")
            .expect("claim")
            .expect("ok");
        let outcome = complete_task(
            &bundle,
            &current.id,
            "See `no/such/file.py`.",
            Some(&conn),
            Some("agent"),
            None,
        )
        .expect("complete");
        assert!(
            outcome.revised && !outcome.dropped,
            "attempt {attempt} should spawn revise child: {outcome:?}"
        );
        let pending =
            list_tasks(&bundle, Some("pending"), None, Some("compass-revise")).expect("list");
        assert_eq!(pending.len(), 1, "expected one pending revise task");
        current = pending.into_iter().next().expect("child");
    }
    assert_eq!(current.attempt, MAX_REVISE_CYCLES + 1);
    claim_task(&bundle, &current.id, "agent")
        .expect("claim final")
        .expect("ok");
    let final_outcome = complete_task(
        &bundle,
        &current.id,
        "See `no/such/file.py`.",
        Some(&conn),
        Some("agent"),
        None,
    )
    .expect("complete final");
    assert!(
        final_outcome.dropped && !final_outcome.revised,
        "final attempt should fail: {final_outcome:?}"
    );
    assert_eq!(
        get_task(&bundle, &current.id)
            .expect("read")
            .expect("task")
            .status,
        "failed"
    );
}

#[test]
fn wiki_page_enrich_has_append_only_output_spec() {
    let spec = output_spec("wiki-page-enrich", &Hash::new());
    assert!(
        spec.to_lowercase().contains("append") || spec.to_lowercase().contains("new"),
        "enrich spec must describe append-only new sections: {spec}"
    );
    assert_ne!(spec, output_spec("wiki-page", &Hash::new()));
}

#[test]
fn doc_link_revise_output_spec_is_removed() {
    assert_eq!(
        output_spec("doc-link-revise", &Hash::new()),
        "Process per the cairn skill."
    );
}

#[test]
fn rebuild_knowledge_index_rolls_back_on_write_failure() {
    let (_bundle_dir, bundle) = scratch_bundle("rebuild-tx");
    let conn = seeded_conn();
    for (id, tag) in [
        ("knowledge/spec/a", "shared"),
        ("knowledge/spec/b", "shared"),
    ] {
        let mut doc = Concept {
            type_: "Knowledge-Spec".into(),
            title: Some(id.into()),
            tags: vec![tag.into()],
            concept_id: id.into(),
            body: "Body.\n".into(),
            ..Default::default()
        };
        bundle.write_concept(&mut doc).expect("doc");
    }
    conn.execute(
        "INSERT INTO knowledge_edges (doc_id, related_id, relation, kind, provenance, created_at) \
         VALUES ('knowledge/spec/keep', 'knowledge/spec/other', 'relates-to', 'extracted', 'seed', 1.0)",
        [],
    )
    .expect("seed edge");
    // Fail on the second inserted derived edge so a non-transactional rebuild
    // leaves the table wiped/partial while a transactional rebuild rolls back.
    conn.execute_batch(
        "CREATE TRIGGER fail_second_edge BEFORE INSERT ON knowledge_edges \
         WHEN NEW.doc_id = 'knowledge/spec/b' \
         BEGIN SELECT RAISE(ABORT, 'simulated write failure'); END;",
    )
    .expect("trigger");

    let err = rebuild_knowledge_index(&conn, &bundle).expect_err("must fail");
    assert!(err.0.contains("simulated write failure"), "{err:?}");
    let kept: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM knowledge_edges WHERE doc_id = 'knowledge/spec/keep'",
            [],
            |r| r.get(0),
        )
        .expect("count");
    assert_eq!(kept, 1, "failed rebuild must roll back prior edges");

    // Drop the trigger and verify derived overlap provenances commit cleanly.
    conn.execute("DROP TRIGGER fail_second_edge", [])
        .expect("drop trigger");
    let mut c = Concept {
        type_: "Knowledge-Spec".into(),
        title: Some("knowledge/spec/c".into()),
        tags: vec!["shared".into()],
        concept_id: "knowledge/spec/c".into(),
        body: "Body.\n".into(),
        extensions: vec![("affects_modules".into(), Yaml::Array(vec![ys("mod/x")]))],
        ..Default::default()
    };
    bundle.write_concept(&mut c).expect("doc c");
    let mut b = bundle.read_concept("knowledge/spec/b").expect("read b");
    set_ext(
        &mut b.extensions,
        "affects_modules",
        Yaml::Array(vec![ys("mod/x")]),
    );
    bundle.write_concept(&mut b).expect("update b");

    let report = rebuild_knowledge_index(&conn, &bundle).expect("rebuild ok");
    assert_eq!(report.docs, 3);
    let prov_bc: String = conn
        .query_row(
            "SELECT provenance FROM knowledge_edges \
             WHERE doc_id = 'knowledge/spec/b' AND related_id = 'knowledge/spec/c'",
            [],
            |r| r.get(0),
        )
        .expect("bc edge");
    assert_eq!(prov_bc, "tag+module-overlap");
    let prov_ab: String = conn
        .query_row(
            "SELECT provenance FROM knowledge_edges \
             WHERE doc_id = 'knowledge/spec/a' AND related_id = 'knowledge/spec/b'",
            [],
            |r| r.get(0),
        )
        .expect("ab edge");
    assert_eq!(prov_ab, "tag-overlap");
}

fn write_isolated_doc(bundle: &Bundle, id: &str) {
    let mut doc = Concept {
        type_: "Knowledge-Spec".into(),
        title: Some(id.into()),
        concept_id: id.into(),
        body: "Isolated doc.\n".into(),
        ..Default::default()
    };
    bundle.write_concept(&mut doc).expect("doc");
}

fn members_of(task: &Task) -> Vec<String> {
    match task.fact("members") {
        Some(Yaml::Array(items)) => items
            .iter()
            .filter_map(|i| match i {
                Yaml::String(s) => Some(s.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Pending doc-link tasks, ordered by member list.
fn pending_doc_link_tasks(bundle: &Bundle) -> Vec<Task> {
    let mut tasks = list_tasks(bundle, Some("pending"), Some("doc-link"), None).expect("list");
    tasks.sort_by_key(members_of);
    tasks
}

#[test]
fn queue_doc_link_tasks_does_not_resurrect_dropped_or_failed_pairs() {
    let (_bundle_dir, bundle) = scratch_bundle("doclink-cover");
    let conn = seeded_conn();
    for id in ["knowledge/spec/a", "knowledge/spec/b"] {
        write_isolated_doc(&bundle, id);
    }
    assert_eq!(queue_doc_link_tasks(&conn, &bundle), 1);
    let tasks = pending_doc_link_tasks(&bundle);
    assert_eq!(tasks.len(), 1);
    assert!(
        drop_task(&bundle, &tasks[0].id, None, true)
            .expect("drop")
            .dropped
    );
    assert_eq!(
        queue_doc_link_tasks(&conn, &bundle),
        0,
        "dropped doc-link pair must not be re-queued"
    );
    update_task(&bundle, &tasks[0].id, |t| t.status = "failed".into()).expect("mark failed");
    assert_eq!(
        queue_doc_link_tasks(&conn, &bundle),
        0,
        "failed doc-link pair must not be re-queued"
    );
}

#[test]
fn queue_doc_link_tasks_queues_only_two_member_units_covering_every_island() {
    let (_bundle_dir, bundle) = scratch_bundle("doclink-units");
    let conn = seeded_conn();
    for id in ["knowledge/spec/a", "knowledge/spec/b", "knowledge/spec/c"] {
        write_isolated_doc(&bundle, id);
    }
    assert_eq!(queue_doc_link_tasks(&conn, &bundle), 2);
    let units: Vec<Vec<String>> = pending_doc_link_tasks(&bundle)
        .iter()
        .map(members_of)
        .collect();
    assert_eq!(
        units,
        vec![
            vec!["knowledge/spec/a", "knowledge/spec/b"],
            vec!["knowledge/spec/a", "knowledge/spec/c"],
        ],
        "every unit pairs two docs: a one-member task can never be completed"
    );
    assert_eq!(
        queue_doc_link_tasks(&conn, &bundle),
        0,
        "covered units are not re-queued"
    );
}

#[test]
fn queue_doc_link_tasks_bridges_disconnected_clusters() {
    let (_bundle_dir, bundle) = scratch_bundle("doclink-bridge");
    let conn = seeded_conn();
    let id = |name: &str| format!("knowledge/spec/{name}");
    for name in ["a1", "a2", "a3", "b1", "b2", "b3"] {
        write_isolated_doc(&bundle, &id(name));
    }
    for (from, to) in [("a1", "a2"), ("a2", "a3"), ("b1", "b2"), ("b2", "b3")] {
        conn.execute(
            "INSERT INTO knowledge_edges VALUES (?1, ?2, 'relates-to', 'derived', 't', 1.0)",
            rusqlite::params![id(from), id(to)],
        )
        .expect("edge");
    }
    assert_eq!(queue_doc_link_tasks(&conn, &bundle), 1);
    let tasks = pending_doc_link_tasks(&bundle);
    assert_eq!(tasks.len(), 1, "one unit per pair of clusters");
    assert_eq!(
        members_of(&tasks[0]),
        vec![id("a1"), id("b1")],
        "the unit must span both clusters"
    );

    // the unit is completable: a cross-cluster edge lies inside its members
    claim_task(&bundle, &tasks[0].id, "")
        .expect("claim")
        .expect("ok");
    let outcome = complete_task(
        &bundle,
        &tasks[0].id,
        &format!("{} relates-to {}", id("a1"), id("b1")),
        Some(&conn),
        None,
        None,
    )
    .expect("complete");
    assert!(outcome.promoted, "errors: {:?}", outcome.errors);
    let bridged: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM knowledge_edges WHERE doc_id = ?1 AND related_id = ?2",
            rusqlite::params![id("a1"), id("b1")],
            |r| r.get(0),
        )
        .expect("bridge edge");
    assert!(bridged >= 1, "the bridge edge must land in the index");
}

#[test]
fn sources_heading_skips_fenced_and_indented_lookalikes() {
    // (body, the line that follows the heading that must be found)
    let cases = [
        // a four-backtick fence holds three-backtick lines and a lookalike footer
        (
            "# Page\n\n````markdown\n## Sources\n- `src/outer.py`\n```\n## Sources\n- `src/inner.py`\n```\n````\n\n## Sources\n- `src/real.py`\n",
            Some("- `src/real.py`"),
        ),
        // a lookalike footer inside a fence opened with info text
        (
            "# Page\n\n```markdown\n## Sources\n- `src/fake.py`\n```\n",
            None,
        ),
        // a fence line carrying info text is content, never a closing fence
        (
            "# Page\n\n```text\n## Sources\n- `src/fake.py`\n```rust\nfn main() {}\n```\n\n## Sources\n- `src/real.py`\n",
            Some("- `src/real.py`"),
        ),
        // tilde fences hold backtick lines and close on tildes only
        (
            "# Page\n\n~~~text\n## Sources\n```\n~~~\n\n## Sources\n- `src/real.py`\n",
            Some("- `src/real.py`"),
        ),
        // an indented heading is code, not a footer
        (
            "# Page\n\n    ## Sources\n    - `src/indented.py`\n\n## Sources\n- `src/real.py`\n",
            Some("- `src/real.py`"),
        ),
        ("# Page\n\n    ## Sources\n    - `src/indented.py`\n", None),
        // an indented fence line opens or closes no fence
        (
            "# Page\n\n    ```\n## Sources\n- `src/real.py`",
            Some("- `src/real.py`"),
        ),
        ("```\n    ```\n## Sources\n- `src/fake.py`\n", None),
        // a backtick inside the info string opens no fence
        (
            "# Page\n\n``` a ` b\n## Sources\n- `src/real.py`\n",
            Some("- `src/real.py`"),
        ),
    ];
    for (body, next) in cases {
        let lines: Vec<&str> = body.lines().collect();
        assert_eq!(
            find_sources_heading(&lines).and_then(|i| lines.get(i + 1).copied()),
            next,
            "{body:?}"
        );
    }
}

#[test]
fn sources_footer_reads_past_fenced_and_indented_lookalikes() {
    let quad = "# Page\n\n````markdown\n## Sources\n- `src/outer.py`\n```\n## Sources\n- `src/inner.py`\n```\n````\n\n## Sources\n- `src/real.py`\n";
    assert_eq!(
        parse_sources_footer(quad),
        Some(vec!["src/real.py".to_string()])
    );
    let indented = "# Page\n\n## Sources\n- `src/a.rs`\n    # not a heading\n- `src/b.rs`\n";
    assert_eq!(
        parse_sources_footer(indented),
        Some(vec!["src/a.rs".to_string(), "src/b.rs".to_string()])
    );
}
