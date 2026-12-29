//! Knowledge and memory unit tests on scratch bundles and in-memory stores.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;
use yaml_rust2::Yaml;
use yaml_rust2::yaml::Hash;

use crate::tools_search::semantic_env;

use super::bundle::{Bundle, DOCUMENT_PAGES_PREFIX};
use super::compass_flow::{
    FlowFacts, coverage_resource, flow_coverage_key, flow_template_body, flow_to_workflow,
    gather_flow_facts, generate_flow_workflow,
};
use super::compass_module::{
    cross_module_deps, detect_gaps, find_compass_concept, gather_module_facts, generate_compass,
    is_promoted_memory, resolve_module, symbols_in_module,
};
use super::concept::{Concept, str_of};
use super::critic::{CriticResult, critic_concept, critic_concept_opts, splice_notes, split_notes};
use super::entries::{accept_link, hash_str, normalize_relationships};
use super::knowledge_docs::{
    add_document, delete_document, drop_doc_link_tasks_for_member, get_document,
    resolve_doc_concept_id,
};
use super::knowledge_index::{doc_islands, supersede_chain};
use super::knowledge_rank::{
    keyword_knowledge_docs, knowledge_vectors_exist, search_knowledge_docs,
    search_knowledge_docs_with_threshold, vector_knowledge_docs,
};
use super::memory::{
    create_memory, decay, delete_memory, demote_memory, get_memory, memory_refs_match,
    promote_memory, rel_cid, set_ext, store_memory,
};
use super::memory_capture::{capture_memory, is_session_bookkeeping};
use super::memory_lifecycle::{
    batch_critic, consolidate_memories, evolve_memory, purge_archived, reflect_store,
};
use super::memory_search::{
    MemoryFilter, rank_memories, record_references_batch, search_memory, unembedded_memory_hint,
};
use super::refs::{
    SYMBOL_IN_FILE_EXACT, SYMBOL_IN_FILE_SELECT, extract_file_refs, extract_symbol_refs,
    symbol_exists_in_file,
};
use super::scoring::score_memory;
use super::tools::get_compass;
use super::util::{
    RedactionCounts, failure_signature, format_iso_utc, parse_iso_ts, slugify, strip_private_data,
    strip_private_data_counted, unique_ref_id, ys,
};
use super::validate::{check_bundle, validate_paths_stale};
use super::workflow::{
    WorkflowStep, add_workflow, check_workflow_staleness, resolve_workflow, sync_workflow,
    sync_workflow_opts,
};

#[test]
fn check_bundle_surfaces_scalar_tags_and_missing_type() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let root =
        std::env::temp_dir().join(format!("cairn-conformance-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&root).expect("root");
    let write = |name: &str, text: &str| {
        std::fs::write(root.join(name), text).expect("write");
    };
    write(
        "int-tags.md",
        "---\ntype: Knowledge-spec\ntitle: t\ntags: 5\n---\nbody\n",
    );
    write(
        "bool-tags.md",
        "---\ntype: Knowledge-spec\ntitle: t\ntags: true\n---\nbody\n",
    );
    write(
        "str-tags.md",
        "---\ntype: Knowledge-spec\ntitle: t\ntags: abc\n---\nbody\n",
    );
    // falsy scalars fall back to [] and report nothing
    write(
        "zero-tags.md",
        "---\ntype: Knowledge-spec\ntitle: t\ntags: 0\n---\nbody\n",
    );
    write(
        "fzero-tags.md",
        "---\ntype: Knowledge-spec\ntitle: t\ntags: 0.0\n---\nbody\n",
    );
    write(
        "false-tags.md",
        "---\ntype: Knowledge-spec\ntitle: t\ntags: false\n---\nbody\n",
    );
    write("no-type.md", "no frontmatter\n");

    let errors = check_bundle(&root);
    let msg = errors.join("\n");
    assert!(
        msg.contains("int-tags.md: Parse error in ")
            && msg.contains("'int' object is not iterable"),
        "scalar int tags must be a parse error: {msg}"
    );
    assert!(
        msg.contains("bool-tags.md: Parse error in ")
            && msg.contains("'bool' object is not iterable"),
        "scalar bool tags must be a parse error: {msg}"
    );
    assert!(
        !msg.contains("str-tags.md"),
        "a string tags value is fine: {msg}"
    );
    for fine in ["zero-tags.md", "fzero-tags.md", "false-tags.md"] {
        assert!(!msg.contains(fine), "falsy scalar tags are silent: {msg}");
    }
    assert!(
        msg.contains("no-type.md: Missing required field: type"),
        "{msg}"
    );
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn slugify_matches_reference_vectors() {
    assert_eq!(
        slugify("golden mcp capture add probe"),
        "golden-mcp-capture-add-probe"
    );
    assert_eq!(slugify("  --Weird__Title!!--  "), "weird-title");
    assert_eq!(slugify("!!!"), "");
    assert_eq!(slugify("x").len(), 1);
}

#[test]
fn frontmatter_split_and_roundtrip() {
    let text = "---\ntype: Tribal-pattern\ntitle: '2026-01-01 probe'\nmemory_score: 0.578\ntags:\n- pattern\n---\n\nBody line.\n";
    let c = Concept::from_text(text, "memory/tribal/x".into());
    assert_eq!(c.type_, "Tribal-pattern");
    assert_eq!(c.title.as_deref(), Some("2026-01-01 probe"));
    assert_eq!(c.ext_f64("memory_score"), Some(0.578));
    assert_eq!(c.tags, vec!["pattern"]);
    assert_eq!(c.body, "Body line.\n");
    let md = c.to_markdown();
    let reparsed = Concept::from_text(&md, c.concept_id.clone());
    assert_eq!(reparsed.title, c.title);
    assert_eq!(reparsed.ext_f64("memory_score"), Some(0.578));
    assert_eq!(reparsed.tags, c.tags);
}

#[test]
fn iso_ts_roundtrip() {
    assert_eq!(format_iso_utc(0), "1970-01-01T00:00:00Z");
    let secs = parse_iso_ts("2026-09-16T19:53:21Z", false).expect("zulu");
    assert_eq!(format_iso_utc(secs), "2026-09-16T19:53:21Z");
    assert!(parse_iso_ts("2026-09-16T19:53:21", false).is_none());
    assert!(parse_iso_ts("2026-09-16T19:53:21", true).is_some());
    let off = parse_iso_ts("2026-09-16T21:53:21+02:00", false).expect("offset");
    assert_eq!(off, secs);
}

#[test]
fn refs_extraction() {
    let body =
        "see `src/main.py` and `helper()` plus `pkg.Mod.fn` not `./gradlew` or `cairn embed`";
    assert_eq!(extract_file_refs(body), vec!["src/main.py"]);
    assert_eq!(extract_symbol_refs(body), vec!["helper()", "pkg.Mod.fn"]);
}

#[test]
fn delete_memory_removes_the_file_and_its_rows() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .subsec_nanos();
    let root = std::env::temp_dir().join(format!("cairn-forget-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(root.join("memory/tribal")).expect("bundle dir");
    std::fs::write(
        root.join("memory/tribal/forget-me.md"),
        "---\ntype: Decision\ntitle: forget me\n---\nbody\n",
    )
    .expect("memory file");
    let bundle = Bundle::new(root.clone());
    let conn = Connection::open_in_memory().expect("mem db");
    conn.execute_batch(
            "CREATE TABLE memory_refs (id TEXT PRIMARY KEY, memory_path TEXT NOT NULL,
                 session_id TEXT NOT NULL, referenced_at TIMESTAMP NOT NULL, context TEXT);
             CREATE TABLE memory_validity (concept_id TEXT PRIMARY KEY, valid_from TEXT NOT NULL,
                 valid_until TEXT, successor_symbol TEXT);
             CREATE TABLE memory_embeddings (doc_id TEXT NOT NULL, chunk_index INTEGER NOT NULL,
                 model TEXT NOT NULL, dim INTEGER NOT NULL, vec BLOB, chunk TEXT, embedded_at TEXT);
             INSERT INTO memory_refs VALUES ('r1', 'memory/tribal/forget-me', 's1', 't', NULL);
             INSERT INTO memory_validity VALUES ('memory/tribal/forget-me', 't', NULL, NULL);
             INSERT INTO memory_embeddings VALUES ('memory/tribal/forget-me', 0, 'm', 1, NULL, NULL, NULL);",
        )
        .expect("schema");

    let deleted = delete_memory(&bundle, "memory/tribal/forget-me", Some(&conn))
        .expect("forget must not fail on the store cleanup");

    assert!(deleted);
    assert!(!root.join("memory/tribal/forget-me.md").exists());
    for table in ["memory_refs", "memory_validity", "memory_embeddings"] {
        let left: i64 = conn
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .expect("count");
        assert_eq!(left, 0, "{table} still holds rows for the forgotten memory");
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn critic_excludes_fence_aware_notes_section() {
    let conn = Connection::open_in_memory().expect("mem db");
    conn.execute_batch(
        "CREATE TABLE files (id INTEGER PRIMARY KEY, repo_id TEXT, path TEXT);
             INSERT INTO files VALUES (1, 'r1', 'src/graph/queries.py');",
    )
    .expect("schema");
    let body = "# Title\n\n## Overview\nprose\n\n## Notes\nkept note\n\n\
                    ~~~sh\n# a shell comment, not a heading\n`no/such/file.py`\n~~~\n";
    let concept = Concept {
        type_: "Wiki-Article".into(),
        concept_id: "wiki/pages/r1/p".into(),
        body: body.into(),
        ..Default::default()
    };
    let result =
        critic_concept_opts(&concept, &conn, Some(&["## Sources"]), false).expect("critic");
    assert!(
        result
            .errors
            .iter()
            .all(|e| e.starts_with("Missing required section")),
        "the Notes section (fence included) must be excluded from the critic: {:?}",
        result.errors
    );
    let (notes, rest) = split_notes(body);
    assert_eq!(
        notes,
        "## Notes\nkept note\n\n~~~sh\n# a shell comment, not a heading\n`no/such/file.py`\n~~~\n"
    );
    assert_eq!(rest, "# Title\n\n## Overview\nprose\n\n");
    assert_eq!(
        splice_notes("# Old\n\n## Notes\nold note\n", "# Fresh\n\nbody line"),
        "# Fresh\n\nbody line\n## Notes\nold note\n"
    );
    assert_eq!(
        splice_notes(
            "# Old\n\n## Notes\nold note\n",
            "# Fresh\n\nbody line\n\n## Notes\nnew note\n"
        ),
        "# Fresh\n\nbody line\n\n## Notes\nold note\n"
    );
}

#[test]
fn strip_private_data_redacts_secrets() {
    let out = strip_private_data("<private>hidden</private> api_key=abcdefghijklmnopqrst uvw");
    assert!(out.contains("[REDACTED]"));
    assert!(!out.contains("abcdefghijklmnopqrst"));
}

#[test]
fn search_knowledge_reads_back_embedded_docs() {
    use crate::tools_search::{floats_to_blob, hash_vec};

    let _embed_guard = crate::EMBED_ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

    // The hash embedder makes the row stamp and the query stamp identical.
    let saved = std::env::var("CAIRN_EMBED_BACKEND").ok();
    unsafe { std::env::set_var("CAIRN_EMBED_BACKEND", "hash") };

    let (_bundle_dir, bundle) = scratch_bundle("kmbed");
    std::fs::create_dir_all(bundle.root.join("knowledge/spec")).expect("spec dir");
    std::fs::write(
        bundle.root.join("knowledge/spec/refund.md"),
        "---\ntype: Knowledge-spec\ntitle: Refund policy\n---\n\
             How does the refund work\n",
    )
    .expect("knowledge doc");
    let conn = Connection::open_in_memory().expect("mem db");
    conn.execute_batch(
        "CREATE TABLE knowledge_embeddings (doc_id TEXT NOT NULL, chunk_index INTEGER NOT NULL,
                 model TEXT NOT NULL, dim INTEGER NOT NULL, vec BLOB NOT NULL, chunk TEXT NOT NULL,
                 embedded_at TEXT, PRIMARY KEY (doc_id, chunk_index, model));",
    )
    .expect("schema");

    // Every token of the query is a stop word or under the 3-char token
    // floor, so the lexical arm returns nothing and only vectors answer.
    let stop_word_query = "how does it work";
    assert!(
        search_knowledge_docs(&conn, &bundle, stop_word_query, 10)
            .expect("no embeddings yet")
            .is_empty()
    );

    let env = semantic_env();
    let chunk = "Refund policy How does the refund work";
    let floats: Vec<f32> = hash_vec(chunk).iter().map(|v| *v as f32).collect();
    conn.execute(
        "INSERT INTO knowledge_embeddings VALUES (?1, 0, ?2, ?3, ?4, ?5, NULL)",
        rusqlite::params![
            "knowledge/spec/refund",
            env.model,
            floats.len() as i64,
            floats_to_blob(&floats),
            chunk
        ],
    )
    .expect("embedding row");

    let hits = search_knowledge_docs(&conn, &bundle, stop_word_query, 10).expect("semantic search");
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].concept_id, "knowledge/spec/refund");
    assert!(hits[0].provenance.starts_with("semantic"), "{hits:?}");
    assert!(hits[0].score > 0.1 && hits[0].score < 1.0, "{hits:?}");

    // A lexical hit wins the slot; the same doc is never listed twice.
    // Multi-token query: stop words ("how does the work") collapse to one
    // token and take the substring fallback, not the ranked path.
    let lexical_query = "refund policy processing";
    let lex = keyword_knowledge_docs(&conn, &bundle, lexical_query, 10).expect("lexical arm");
    assert_eq!(lex.len(), 1, "{lex:?}");
    let hits = search_knowledge_docs(&conn, &bundle, lexical_query, 10).expect("merged");
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].concept_id, "knowledge/spec/refund");
    assert_eq!(hits[0].provenance, "lexical_knowledge", "{hits:?}");

    unsafe {
        match saved {
            Some(previous) => std::env::set_var("CAIRN_EMBED_BACKEND", previous),
            None => std::env::remove_var("CAIRN_EMBED_BACKEND"),
        }
    }
}

#[test]
fn failure_signature_matches_the_recurrence_key() {
    // Pinned recurrence keys.
    assert_eq!(
        failure_signature("Bash", "Traceback: /opt/venv/lib/site.py:1 boom pid 4242"),
        "086e3a1aee6ab843"
    );
    assert_eq!(
        failure_signature("Bash", "boom at run 12"),
        "cf4d6e110e671a9a"
    );
    assert_eq!(failure_signature("Bash", ""), "c74a3dc103bd23fe");
    assert_eq!(
        failure_signature("Bash", "ünïcödé Ωmega 42 /tmp/ä"),
        "908410bfb05e8f2b"
    );
    assert_eq!(
        failure_signature("Bash", &"x".repeat(500)),
        "770c9df9cbed9c4f"
    );
}

#[test]
fn failure_signature_normalizes_case_paths_digits_uuid_hex() {
    let base = failure_signature("Bash", "Error: /Users/me/proj/x.js:42 not found");
    assert_eq!(
        base,
        failure_signature("Bash", "error: /var/lib/other/y.py:99 NOT FOUND")
    );
    assert_eq!(
        failure_signature("Bash", "boom attempt 1 of 3"),
        failure_signature("Bash", "boom attempt 27 of 3")
    );
    assert_eq!(
        failure_signature("Bash", "corrupt cache 550e8400-e29b-41d4-a716-446655440000"),
        failure_signature("Bash", "corrupt cache a1b2c3d4-e5f6-4a1b-8c2d-9e0f1a2b3c4d")
    );
    assert_eq!(
        failure_signature("Bash", "checksum deadbeefcafe mismatch"),
        failure_signature("Bash", "checksum 1234567890abcdef mismatch")
    );
    assert_ne!(
        base,
        failure_signature("Read", "/Users/me/proj/x.js:42 not found")
    );
}

#[test]
fn lock_open_failure_does_not_defuse_later_locks() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    // root is a regular file: opening root/.okf.lock always fails
    let root = std::env::temp_dir().join(format!("cairn-lockfail-{}-{nanos}", std::process::id()));
    std::fs::write(&root, "not a dir").expect("root file");
    let bundle = Bundle::new(&root);
    assert!(bundle.lock().is_err(), "first acquire must fail");
    // a failed acquire must not read as nested later: the second call has
    // to try the flock again (and fail again), never return a no-op guard
    assert!(bundle.lock().is_err(), "second acquire must also fail");
    std::fs::remove_file(&root).ok();
}

fn scratch_bundle(tag: &str) -> (tempfile::TempDir, Bundle) {
    let dir = tempfile::Builder::new()
        .prefix(&format!("cairn-km-{tag}-"))
        .tempdir()
        .expect("bundle dir");
    let bundle = Bundle::new(dir.path().to_path_buf());
    (dir, bundle)
}

fn write_memory(bundle: &Bundle, cid: &str, title: &str, body: &str, exts: &[(&str, Yaml)]) {
    let mut concept = Concept {
        type_: "Tribal-decision".into(),
        title: Some(title.into()),
        description: Some(title.into()),
        tags: vec!["decision".into()],
        concept_id: cid.into(),
        body: body.into(),
        ..Default::default()
    };
    for (k, v) in exts {
        set_ext(&mut concept.extensions, k, v.clone());
    }
    bundle.write_concept(&mut concept).expect("write");
}

#[test]
fn reflect_store_sets_verdicts_and_is_idempotent() {
    let (_bundle_dir, bundle) = scratch_bundle("reflect");
    write_memory(
        &bundle,
        "memory/tribal/old",
        "old",
        "Cites `LiveSym`.\n",
        &[
            ("memory_tier", ys("tribal")),
            ("memory_superseded_by", ys("memory/tribal/new")),
        ],
    );
    write_memory(
        &bundle,
        "memory/tribal/new",
        "new",
        "Cites `LiveSym` too.\n",
        &[("memory_tier", ys("tribal"))],
    );
    write_memory(
        &bundle,
        "memory/tribal/dropped",
        "dropped",
        "Cites `DeadSym`.\n",
        &[
            ("memory_tier", ys("tribal")),
            ("memory_refs_baseline", Yaml::Real("1.0".into())),
        ],
    );
    let conn = Connection::open_in_memory().expect("mem db");
    conn.execute_batch(
        "CREATE TABLE symbols (name TEXT, qualified_name TEXT);
             CREATE TABLE files (repo_id TEXT, path TEXT);
             INSERT INTO symbols VALUES ('LiveSym', 'mod.LiveSym');",
    )
    .expect("schema");

    let summary = reflect_store(&bundle, &conn).expect("reflect");
    assert_eq!(summary.changed, 3, "all three change on the first pass");
    assert_eq!(summary.unchanged, 0);
    assert_eq!(summary.contested, 1);

    let old = bundle.read_concept("memory/tribal/old").expect("old");
    assert_eq!(old.ext_str("memory_stance"), Some("contested"));
    assert_eq!(old.ext_str("memory_stance_peer"), Some("memory/tribal/new"));
    assert_eq!(old.ext_f64("memory_refs_baseline"), Some(1.0));
    let new = bundle.read_concept("memory/tribal/new").expect("new");
    assert_eq!(new.ext_str("memory_stance"), Some("preferred"));
    let dropped = bundle
        .read_concept("memory/tribal/dropped")
        .expect("dropped");
    assert_eq!(dropped.ext_str("memory_stance"), Some("tentative"));
    assert_eq!(
        dropped.ext_f64("memory_refs_baseline"),
        Some(1.0),
        "the baseline is a high-water mark and must not fall"
    );

    let again = reflect_store(&bundle, &conn).expect("reflect again");
    assert_eq!(again.changed, 0, "reflect is idempotent");
    assert_eq!(again.unchanged, 3);
    assert_eq!(again.contested, 1);
    std::fs::remove_dir_all(&bundle.root).ok();
}

#[test]
fn consolidate_merges_same_title_raws_into_tribal() {
    let (_bundle_dir, bundle) = scratch_bundle("consolidate");
    write_memory(
        &bundle,
        "memory/raw/one",
        "golden pair",
        "First body.\n",
        &[("memory_tier", ys("raw"))],
    );
    write_memory(
        &bundle,
        "memory/raw/two",
        "Golden Pair",
        "Second body.\n",
        &[("memory_tier", ys("raw"))],
    );
    write_memory(
        &bundle,
        "memory/raw/other",
        "unrelated",
        "Stays raw.\n",
        &[("memory_tier", ys("raw"))],
    );
    let conn = Connection::open_in_memory().expect("mem db");
    conn.execute_batch(
        "CREATE TABLE memory_refs (id TEXT PRIMARY KEY, memory_path TEXT NOT NULL,
                 session_id TEXT NOT NULL, referenced_at TIMESTAMP NOT NULL, context TEXT);
             CREATE TABLE memory_validity \
             (concept_id TEXT PRIMARY KEY, valid_from TEXT, valid_until TEXT, \
              successor_symbol TEXT);
             CREATE TABLE memory_embeddings \
             (doc_id TEXT, chunk_index INTEGER, model TEXT, dim INTEGER, vec BLOB, \
              chunk TEXT, embedded_at TIMESTAMP);",
    )
    .expect("schema");

    let count = consolidate_memories(&bundle, Some(&conn)).expect("consolidate");
    assert_eq!(count, 2, "both same-title sources are archived");
    let remaining: Vec<String> = bundle
        .list_concepts(Some("memory/raw"))
        .into_iter()
        .filter(|cid| cid != "memory/raw/other")
        .collect();
    assert!(remaining.is_empty(), "sources leave memory/raw");
    let unified = bundle
        .list_concepts(Some("memory/tribal"))
        .into_iter()
        .find_map(|cid| bundle.read_concept(&cid).ok())
        .expect("unified tribal concept");
    assert_eq!(unified.title.as_deref(), Some("golden pair"));
    assert!(unified.body.contains("First body."));
    assert!(unified.body.contains("---"));
    assert!(unified.body.contains("Second body."));
    let sources = unified.ext("consolidated_from").expect("consolidated_from");
    match sources {
        Yaml::Array(items) => assert_eq!(items.len(), 2),
        other => panic!("consolidated_from must be a list: {other:?}"),
    }
    assert_eq!(
        bundle.list_concepts(Some("memory/archived")).len(),
        2,
        "both sources are archived"
    );
    std::fs::remove_dir_all(&bundle.root).ok();
}

fn compass_conn() -> Connection {
    let conn = Connection::open_in_memory().expect("mem db");
    conn.execute_batch(
            "CREATE TABLE repos (id TEXT, path TEXT);
             CREATE TABLE files (id INTEGER PRIMARY KEY, repo_id TEXT, path TEXT);
             CREATE TABLE symbols (id TEXT PRIMARY KEY, file_id INTEGER, name TEXT, \
              kind TEXT, qualified_name TEXT, line_start INTEGER);
             CREATE TABLE edges (id INTEGER PRIMARY KEY, source_id TEXT, target_id TEXT, kind TEXT);",
        )
        .expect("schema");
    conn
}

#[test]
fn resolve_module_infers_repo_and_errors_on_ambiguity() {
    let conn = compass_conn();
    conn.execute_batch(
        "INSERT INTO repos VALUES ('ra', '/x/ra'), ('rb', '/x/rb');
             INSERT INTO files VALUES (1, 'ra', 'app/mod/a.py');
             INSERT INTO files VALUES (2, 'rb', 'app/mod/b.py');",
    )
    .expect("seed");
    let err = resolve_module(&conn, "app/mod", None).expect_err("ambiguous");
    assert!(
        err.0.contains("exists in multiple repos (ra, rb)"),
        "ambiguity error: {}",
        err.0
    );
    let (repo, module) = resolve_module(&conn, "rb/app/mod", None).expect("anchor");
    assert_eq!(repo.as_deref(), Some("rb"));
    assert_eq!(module, "app/mod");
    let err = resolve_module(&conn, "/", None).expect_err("empty");
    assert_eq!(err.0, "module path is empty");
}

#[test]
fn coverage_resource_collision_classes() {
    let unique = vec!["a/x.py".to_string()];
    assert_eq!(
        coverage_resource("f", "a/x.py", &unique, &["1".to_string()], "1"),
        "f"
    );
    let distinct_base = vec!["a/x.py".to_string(), "b/y.py".to_string()];
    assert_eq!(
        coverage_resource("f", "a/x.py", &distinct_base, &["1".to_string()], "1"),
        "f#x.py"
    );
    let same_base = vec!["a/x.py".to_string(), "b/x.py".to_string()];
    assert_eq!(
        coverage_resource("f", "a/x.py", &same_base, &["1".to_string()], "1"),
        "f#a/x.py"
    );
    assert_eq!(
        coverage_resource(
            "f",
            "a/x.py",
            &same_base,
            &["1".to_string(), "2".to_string()],
            "9"
        ),
        "f#a/x.py-9"
    );
}

/// Two five-symbol modules under repo `ra`: `app/foo` and `app/foobar`.
fn seed_gap_modules(conn: &Connection) {
    let mut seed = String::from("INSERT INTO repos VALUES ('ra', '/x/ra');");
    for i in 0..5 {
        seed.push_str(&format!(
            "INSERT INTO files VALUES ({}, 'ra', 'app/foo/a{}.py');",
            i + 1,
            i
        ));
        seed.push_str(&format!(
            "INSERT INTO symbols VALUES ('s{}', {}, 'sym{}', 'function', 'sym{}', 1);",
            i,
            i + 1,
            i,
            i
        ));
    }
    for i in 0..5 {
        seed.push_str(&format!(
            "INSERT INTO files VALUES ({}, 'ra', 'app/foobar/b{}.py');",
            i + 10,
            i
        ));
        seed.push_str(&format!(
            "INSERT INTO symbols VALUES ('t{}', {}, 'tym{}', 'function', 'tym{}', 1);",
            i,
            i + 10,
            i,
            i
        ));
    }
    conn.execute_batch(&seed).expect("seed modules");
}

fn guide(resource: &str) -> Concept {
    Concept {
        type_: "Compass".to_string(),
        title: Some("app / foo".into()),
        resource: Some(resource.to_string()),
        tags: vec!["ra".to_string()],
        concept_id: "compass/app-foo".into(),
        body: String::new(),
        ..Default::default()
    }
}

#[test]
fn detect_gaps_matches_coverage_on_segment_boundaries() {
    let conn = compass_conn();
    seed_gap_modules(&conn);
    let (_bundle_dir, bundle) = scratch_bundle("gaps");
    let mut concept = guide("app/foo");
    bundle.write_concept(&mut concept).expect("write");

    let gaps = detect_gaps(&conn, &bundle);
    assert_eq!(
        gaps,
        vec!["ra/app/foobar".to_string()],
        "app/foo covers only its own segment: {gaps:?}"
    );
    std::fs::remove_dir_all(&bundle.root).ok();
}

#[test]
fn promoted_memories_are_neither_coverage_nor_guides() {
    let conn = compass_conn();
    seed_gap_modules(&conn);
    let (_bundle_dir, bundle) = scratch_bundle("promoted");
    // A promoted memory carries its source path as the resource, like a guide.
    let mut promoted = guide("app/foo");
    promoted.title = Some("Refund rule".into());
    promoted.tags = vec!["decision".to_string()];
    promoted.concept_id = "compass/promoted-refund-rule-1a2b3c".into();
    set_ext(&mut promoted.extensions, "memory_status", ys("canonical"));
    bundle.write_concept(&mut promoted).expect("write");

    assert_eq!(
        detect_gaps(&conn, &bundle),
        vec!["ra/app/foo".to_string(), "ra/app/foobar".to_string()],
        "a promoted memory covers no module"
    );
    assert!(
        find_compass_concept(&bundle, "app/foo")
            .expect("find")
            .is_none()
    );
    assert!(
        get_compass(&bundle, "app/foo")
            .expect("compass")
            .starts_with("No compass file found for 'app/foo'")
    );

    let mut concept = guide("app/foo");
    bundle.write_concept(&mut concept).expect("write");
    assert_eq!(
        find_compass_concept(&bundle, "app/foo")
            .expect("find")
            .map(|c| rel_cid(&bundle, &c.concept_id)),
        Some("compass/app-foo".to_string())
    );
    assert!(
        get_compass(&bundle, "app/foo")
            .expect("compass")
            .starts_with("# app / foo")
    );
    std::fs::remove_dir_all(&bundle.root).ok();
}

#[test]
fn generate_compass_builds_identity_and_kind_summary() {
    let conn = compass_conn();
    let mut seed = String::from("INSERT INTO repos VALUES ('ra', '/x/ra');");
    let mut edges = String::new();
    for i in 0..4 {
        seed.push_str(&format!(
            "INSERT INTO files VALUES ({}, 'ra', 'app/mod/a{}.py');",
            i + 1,
            i
        ));
        let kind = if i == 3 { "class" } else { "function" };
        seed.push_str(&format!(
            "INSERT INTO symbols VALUES ('s{}', {}, 'sym{}', '{}', 'sym{}', 1);",
            i,
            i + 1,
            i,
            kind,
            i
        ));
        for e in 0..(if i == 0 { 21 } else { 6 }) {
            edges.push_str(&format!(
                "INSERT INTO edges VALUES (NULL, 'ext{}', 's{}', 'calls');",
                e, i
            ));
        }
    }
    conn.execute_batch(&seed).expect("seed");
    conn.execute_batch(&edges).expect("edges");
    let (_bundle_dir, bundle) = scratch_bundle("gencompass");
    let concept = generate_compass(&conn, &bundle, "app/mod", None).expect("generate");
    assert_eq!(concept.concept_id, "compass/app-mod");
    assert_eq!(concept.title.as_deref(), Some("app / mod"));
    assert_eq!(concept.tags, vec!["ra", "app", "mod"]);
    assert!(concept.body.contains("- 4 symbols: function(3), class(1)"));
    assert!(
        concept
            .body
            .contains("- `a0.py` - ra (refs: 21; e.g. sym0)")
    );
    assert!(
        concept
            .body
            .contains("- `a0.py` is a high-traffic file (21 incoming refs); changes ripple")
    );
    assert!(concept.body.contains("# Tribal Knowledge"));
    std::fs::remove_dir_all(&bundle.root).ok();
}

#[test]
fn module_match_is_segment_anchored_mid_path() {
    let conn = compass_conn();
    conn.execute_batch(
        "INSERT INTO repos VALUES ('ra', '/x/ra');
             INSERT INTO files VALUES (1, 'ra', 'src/cairn/graph/a.py');
             INSERT INTO files VALUES (2, 'ra', 'other/mod/b.py');
             INSERT INTO symbols VALUES ('s1', 1, 'sym1', 'function', 'sym1', 1);
             INSERT INTO symbols VALUES ('s2', 2, 'sym2', 'function', 'sym2', 1);",
    )
    .expect("seed");
    let (repo, module) = resolve_module(&conn, "cairn/graph", None).expect("resolve");
    assert_eq!(repo.as_deref(), Some("ra"));
    assert_eq!(module, "cairn/graph");
    let symbols = symbols_in_module(&conn, "cairn/graph", repo.as_deref()).expect("symbols");
    assert_eq!(
        symbols.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        vec!["sym1"],
        "the mid-path `%/{module}/%` arm must match src/cairn/graph/a.py"
    );
}

#[test]
fn cross_module_deps_survives_single_segment_targets() {
    let conn = compass_conn();
    conn.execute_batch(
        "INSERT INTO repos VALUES ('ra', '/x/ra');
             INSERT INTO files VALUES (1, 'ra', 'src/app/mod/a.py');
             INSERT INTO files VALUES (2, 'ra', 'conftest.py');
             INSERT INTO symbols VALUES ('s1', 1, 'in_mod', 'function', 'in_mod', 1);
             INSERT INTO symbols VALUES ('s2', 2, 'conf_fn', 'function', 'conf_fn', 1);
             INSERT INTO edges VALUES (1, 's1', 's2', 'calls');",
    )
    .expect("seed");
    let deps = cross_module_deps(&conn, "src/app/mod", Some("ra")).expect("deps");
    assert_eq!(deps, vec!["ra/conftest.py".to_string()]);
}

// --- memory lifecycle, ids, critic, compass ---

/// Pins the embed backend and config home until dropped; serializes on the env lock.
struct EmbedEnvPin {
    _guard: std::sync::MutexGuard<'static, ()>,
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
}

impl EmbedEnvPin {
    fn new(backend: Option<&str>, home: &Path) -> Self {
        let guard = crate::EMBED_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut saved = Vec::new();
        for key in ["CAIRN_EMBED_BACKEND", "CAIRN_HOME"] {
            saved.push((key, std::env::var_os(key)));
        }
        // SAFETY: every env-mutating embedding test holds EMBED_ENV_LOCK.
        unsafe {
            match backend {
                Some(value) => std::env::set_var("CAIRN_EMBED_BACKEND", value),
                None => std::env::remove_var("CAIRN_EMBED_BACKEND"),
            }
            std::env::set_var("CAIRN_HOME", home);
        }
        Self {
            _guard: guard,
            saved,
        }
    }
}

impl Drop for EmbedEnvPin {
    fn drop(&mut self) {
        // SAFETY: still holding EMBED_ENV_LOCK.
        unsafe {
            for (key, value) in &self.saved {
                match value {
                    Some(value) => std::env::set_var(key, value),
                    None => std::env::remove_var(key),
                }
            }
        }
    }
}

/// Graph-free store schema: the memory projection tables plus bare files/symbols.
fn memory_conn() -> Connection {
    let conn = Connection::open_in_memory().expect("mem db");
    conn.execute_batch(
        "CREATE TABLE files (repo_id TEXT, path TEXT);
             CREATE TABLE symbols (name TEXT, qualified_name TEXT);
             CREATE TABLE memory_refs (id TEXT PRIMARY KEY, memory_path TEXT NOT NULL,
                 session_id TEXT NOT NULL, referenced_at TIMESTAMP NOT NULL, context TEXT);
             CREATE TABLE memory_validity (concept_id TEXT PRIMARY KEY, valid_from TEXT NOT NULL,
                 valid_until TEXT, successor_symbol TEXT);
             CREATE TABLE memory_embeddings (doc_id TEXT NOT NULL,
                 chunk_index INTEGER NOT NULL DEFAULT 0, model TEXT NOT NULL,
                 dim INTEGER NOT NULL, vec BLOB NOT NULL, chunk TEXT NOT NULL,
                 embedded_at TIMESTAMP, PRIMARY KEY (doc_id, chunk_index, model));",
    )
    .expect("memory schema");
    conn
}

/// One scalar from a query.
fn scalar<T: rusqlite::types::FromSql>(
    conn: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
) -> T {
    conn.query_row(sql, params, |r| r.get(0))
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
}

fn days_ago(days: i64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_secs() as i64;
    format_iso_utc(now - days * 86_400)
}

fn backdate(bundle: &Bundle, cid: &str, ts: &str) {
    let mut concept = bundle.read_concept(cid).expect("read");
    concept.timestamp = Some(ts.to_string());
    bundle.write_concept(&mut concept).expect("backdate");
}

/// A `promotion_history` list of `(date, action)` rows.
fn history(entries: &[(&str, &str)]) -> Yaml {
    Yaml::Array(
        entries
            .iter()
            .map(|(date, action)| {
                let mut h = Hash::new();
                h.insert(ys("date"), ys(*date));
                h.insert(ys("action"), ys(*action));
                h.insert(ys("score"), Yaml::Real("0.5".into()));
                Yaml::Hash(h)
            })
            .collect(),
    )
}

fn critic_brief(result: &CriticResult) -> String {
    format!(
        "passed={} quality={} errors={:?} warnings={:?}",
        result.passed, result.quality_score, result.errors, result.warnings
    )
}

fn promotion_actions(bundle: &Bundle, cid: &str) -> Vec<String> {
    let concept = bundle.read_concept(cid).expect("read");
    match concept.ext("promotion_history") {
        Some(Yaml::Array(items)) => items
            .iter()
            .map(|item| match item {
                Yaml::Hash(h) => str_of(h.get(&ys("action"))).unwrap_or_default(),
                other => format!("{other:?}"),
            })
            .collect(),
        other => panic!("promotion_history must be a list: {other:?}"),
    }
}

#[test]
fn validate_paths_stale_reports_only_dead_refs() {
    let (_bundle_dir, bundle) = scratch_bundle("stale");
    let conn = memory_conn();
    conn.execute_batch("INSERT INTO files VALUES ('r1', 'src/main.py');")
        .expect("seed");
    write_memory(
        &bundle,
        "memory/tribal/plain",
        "plain",
        "No refs at all.\n",
        &[("memory_tier", ys("tribal"))],
    );
    write_memory(
        &bundle,
        "memory/tribal/live",
        "live",
        "Cites `src/main.py`.\n",
        &[("memory_tier", ys("tribal"))],
    );
    write_memory(
        &bundle,
        "memory/tribal/dead",
        "dead",
        "Cites `ghost_fn`.\n",
        &[("memory_tier", ys("tribal"))],
    );
    write_memory(
        &bundle,
        "_tasks/golden-catalog",
        "task",
        "Cites `ghost_fn` too.\n",
        &[],
    );
    write_memory(
        &bundle,
        "_tasks/golden-catalog.result",
        "result",
        "plain result\n",
        &[],
    );

    let stale = validate_paths_stale(&conn, &bundle);
    let ids: Vec<&str> = stale.iter().map(|s| s.concept_id.as_str()).collect();
    assert_eq!(ids, vec!["memory/tribal/dead"], "{stale:?}");
    assert_eq!(stale[0].verified, 0.0);
}

#[test]
fn recalled_tribal_memory_survives_decay_with_relative_ref_rows() {
    let _embed_guard = crate::EMBED_ENV_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let (_bundle_dir, bundle) = scratch_bundle("recalldecay");
    let conn = memory_conn();
    write_memory(
        &bundle,
        "memory/tribal/used",
        "probe used memory",
        "body\n",
        &[("memory_tier", ys("tribal"))],
    );
    write_memory(
        &bundle,
        "memory/tribal/legacy",
        "legacy entry",
        "body\n",
        &[("memory_tier", ys("tribal"))],
    );
    let created = days_ago(100);
    backdate(&bundle, "memory/tribal/used", &created);
    backdate(&bundle, "memory/tribal/legacy", &created);
    // A row written when the store lived elsewhere, keyed by that absolute path.
    record_references_batch(
        &conn,
        &[(
            "/old/home/.knowledge/memory/tribal/legacy".to_string(),
            "ctx".to_string(),
        )],
        "s0",
    );

    search_memory(
        &conn,
        &bundle,
        "probe used memory",
        None,
        Some("s1"),
        false,
        None,
    )
    .expect("search");

    let (expired, archived) = decay(&bundle, 7, 90, Some(&conn)).expect("decay");
    assert_eq!(
        (expired, archived),
        (0, 0),
        "a recalled tribal memory must stay tribal"
    );
    let stored: String = scalar(
        &conn,
        "SELECT memory_path FROM memory_refs WHERE session_id = 's1'",
        rusqlite::params![],
    );
    assert_eq!(
        stored, "memory/tribal/used",
        "recall rows are keyed by the relative id"
    );
}

#[test]
fn ref_predicate_ignores_the_separator_of_an_absolute_id() {
    for (native, posix) in [
        (
            "\\old\\home\\.knowledge\\memory\\tribal\\mover",
            "/old/home/.knowledge/memory/tribal/mover",
        ),
        (
            "C:\\old\\home\\.knowledge\\memory\\tribal\\mover",
            "C:/old/home/.knowledge/memory/tribal/mover",
        ),
    ] {
        let (native_predicate, native_params) = memory_refs_match(native).expect("predicate");
        let (posix_predicate, posix_params) = memory_refs_match(posix).expect("predicate");
        assert_eq!(native_predicate, posix_predicate, "{native}");
        assert_eq!(native_params, posix_params, "{native}");
    }
    // A relative id is already in its stored form.
    let (_, params) = memory_refs_match("memory/tribal/mover").expect("predicate");
    assert_eq!(params[0], "memory/tribal/mover");
}

#[test]
fn tier_move_and_delete_carry_legacy_absolute_ref_rows() {
    let (_bundle_dir, bundle) = scratch_bundle("absrefs");
    let conn = memory_conn();
    write_memory(
        &bundle,
        "memory/tribal/mover",
        "mover",
        "body\n",
        &[("memory_tier", ys("tribal"))],
    );
    write_memory(
        &bundle,
        "memory/tribal/gone",
        "gone",
        "body\n",
        &[("memory_tier", ys("tribal"))],
    );
    record_references_batch(
        &conn,
        &[
            (
                "/old/home/.knowledge/memory/tribal/mover".to_string(),
                "c".to_string(),
            ),
            (
                "/old/home/.knowledge/memory/tribal/gone".to_string(),
                "c".to_string(),
            ),
        ],
        "s0",
    );

    let mover = bundle.read_concept("memory/tribal/mover").expect("read");
    let signals = score_memory(&mover, &conn).expect("score");
    assert_eq!(
        signals["cross_session_refs"], 1.0,
        "absolute-form rows count as recalls"
    );

    let moved = demote_memory(&bundle, "memory/tribal/mover", "raw", Some(&conn))
        .expect("demote")
        .expect("moved");
    let carried: i64 = scalar(
        &conn,
        "SELECT COUNT(*) FROM memory_refs WHERE memory_path = ?1",
        rusqlite::params![&moved],
    );
    let orphaned: i64 = scalar(
        &conn,
        "SELECT COUNT(*) FROM memory_refs WHERE memory_path LIKE '/old/home/%/mover'",
        rusqlite::params![],
    );
    assert_eq!(
        (carried, orphaned),
        (1, 0),
        "a tier move re-keys absolute-form rows"
    );

    assert!(delete_memory(&bundle, "memory/tribal/gone", Some(&conn)).expect("forget"));
    let left: i64 = scalar(
        &conn,
        "SELECT COUNT(*) FROM memory_refs WHERE memory_path LIKE '%/gone'",
        rusqlite::params![],
    );
    assert_eq!(left, 0, "forgetting removes absolute-form rows too");
}

#[test]
fn document_ids_are_never_bare_hidden_or_shared() {
    let (_bundle_dir, bundle) = scratch_bundle("docids");
    let add = |title: &str, body: &str| {
        add_document(
            &bundle,
            title,
            body,
            "spec",
            Vec::new(),
            Vec::new(),
            Vec::new(),
            None,
            None,
            None,
            None,
            None,
            "manual",
        )
        .expect("add")
    };
    let jp = add("支払いルール", "A");
    let jp2 = add("返金ルール", "B");
    assert_ne!(jp, "knowledge/spec/");
    assert_ne!(jp, jp2, "two non-ASCII titles get distinct ids");
    let index = add("Index", "I");
    let log = add("Log", "L");
    assert_ne!(index, "knowledge/spec/index");
    assert_ne!(log, "knowledge/spec/log");
    let long_a = "Payment reversal handling for duplicated webhook deliveries in the EU - part 1";
    let long_b = "Payment reversal handling for duplicated webhook deliveries in the EU - part 2";
    let a = add(long_a, "A");
    let b = add(long_b, "B");
    assert_ne!(a, b, "truncated slugs are disambiguated");
    assert!(
        !a.contains("--") && !b.contains("--"),
        "no double dash in a disambiguated id: {a} / {b}"
    );
    let cased = add("Payment Rules", "P");
    let cased2 = add("payment rules", "p");
    assert_ne!(cased, cased2, "different titles never share an id");
    // Re-adding the same (untruncated) title replaces in place.
    assert_eq!(add("Payment Rules", "P2"), cased);
    let listed = bundle.list_concepts(Some("knowledge/spec"));
    for id in [&jp, &jp2, &index, &log, &a, &b, &cased, &cased2] {
        assert!(listed.contains(id), "{id} must be listable: {listed:?}");
    }
    assert_eq!(listed.len(), 8, "{listed:?}");
    assert_eq!(
        get_document(&bundle, &cased)
            .expect("read")
            .expect("doc")
            .body,
        "P2"
    );

    let workflow = add_workflow(
        &bundle,
        "デプロイ手順",
        vec![WorkflowStep {
            name: Some("Step".into()),
            ..Default::default()
        }],
        Vec::new(),
        Vec::new(),
        Vec::new(),
        None,
    )
    .expect("workflow");
    assert!(
        bundle
            .list_concepts(Some("knowledge/workflow"))
            .contains(&workflow)
    );
    assert!(
        resolve_workflow(&bundle, "デプロイ手順")
            .expect("resolve")
            .is_some()
    );

    let mut memory = create_memory(
        "decision",
        "支払いルール",
        "body",
        None,
        0.7,
        None,
        None,
        None,
        None,
        None,
    )
    .expect("memory");
    let memory_id = store_memory(&mut memory, &bundle, "tribal", None, None).expect("store");
    assert!(
        bundle
            .list_concepts(Some("memory/tribal"))
            .contains(&memory_id)
    );
}

#[test]
fn delete_memory_refuses_paths_that_leave_the_memory_namespace() {
    let (_bundle_dir, bundle) = scratch_bundle("forgetns");
    std::fs::create_dir_all(bundle.root.join("compass")).expect("dir");
    std::fs::create_dir_all(bundle.root.join("memory/raw")).expect("dir");
    std::fs::write(
        bundle.root.join("compass/module-guide.md"),
        "---\ntype: Compass\ntitle: module\n---\nbody\n",
    )
    .expect("file");
    std::fs::write(bundle.root.join("log.md"), "# OKF Bundle Log\n").expect("log");
    std::fs::write(
        bundle.root.join("memory/raw/corrupt.md"),
        [0xffu8, 0xfe, 0x00, 0x80],
    )
    .expect("corrupt");

    for target in [
        "compass/module-guide",
        "memory/../compass/module-guide",
        "memory/../log",
    ] {
        assert!(
            !delete_memory(&bundle, target, None).expect("refuse"),
            "{target}"
        );
    }
    assert!(bundle.root.join("compass/module-guide.md").exists());
    assert!(bundle.root.join("log.md").exists());
    assert!(
        delete_memory(&bundle, "memory/raw/corrupt", None).expect("delete corrupt"),
        "an unreadable memory file is still forgettable"
    );
    assert!(!bundle.root.join("memory/raw/corrupt.md").exists());
}

#[test]
fn unembedded_hint_counts_memory_rows_under_the_resolved_model() {
    let (_bundle_dir, bundle) = scratch_bundle("hint");
    write_memory(
        &bundle,
        "memory/tribal/one",
        "one",
        "body\n",
        &[("memory_tier", ys("tribal"))],
    );
    write_memory(
        &bundle,
        "memory/tribal/two",
        "two",
        "body\n",
        &[("memory_tier", ys("tribal"))],
    );
    write_memory(
        &bundle,
        "compass/promoted-three",
        "three",
        "body\n",
        &[("memory_status", ys("canonical"))],
    );
    let conn = memory_conn();
    for doc in [
        "memory/tribal/one",
        "memory/tribal/two",
        "compass/promoted-three",
    ] {
        conn.execute(
            "INSERT INTO memory_embeddings VALUES (?1, 0, ?2, 256, X'00', '', NULL)",
            rusqlite::params![doc, crate::tools_search::HASH_MODEL],
        )
        .expect("embedding row");
    }
    let hint = |conn: &Connection| unembedded_memory_hint(conn, &bundle).expect("hint");

    // The default (`local`) backend stamps rows with the hash model.
    {
        let _pin = EmbedEnvPin::new(None, &bundle.root);
        assert_eq!(
            hint(&conn),
            "",
            "everything is embedded under the resolved model"
        );
    }
    conn.execute(
        "DELETE FROM memory_embeddings WHERE doc_id = 'memory/tribal/two'",
        rusqlite::params![],
    )
    .expect("drop row");
    {
        let _pin = EmbedEnvPin::new(Some("hash"), &bundle.root);
        assert_eq!(
            hint(&conn),
            "(1 of 2 memories not yet embedded -- run `cairn memory embed` for semantic recall)",
            "a non-memory row is not a memory embedding"
        );
    }
}

#[test]
fn failed_validity_write_removes_a_freshly_written_memory_file() {
    let (_bundle_dir, bundle) = scratch_bundle("validity");
    // No memory_validity table: the projection write fails after the file write.
    let conn = Connection::open_in_memory().expect("mem db");
    let mut fresh = create_memory(
        "decision",
        "fresh capture",
        "body",
        None,
        0.7,
        None,
        None,
        None,
        None,
        None,
    )
    .expect("memory");
    let err = store_memory(&mut fresh, &bundle, "tribal", None, Some(&conn))
        .expect_err("no validity table");
    assert!(err.0.contains("memory_validity"), "{err}");
    assert!(
        bundle.list_concepts(Some("memory/")).is_empty(),
        "a failed fresh capture must leave no file behind"
    );

    write_memory(
        &bundle,
        "memory/drafts/kept",
        "kept",
        "body\n",
        &[("memory_tier", ys("drafts"))],
    );
    let mut kept = bundle.read_concept("memory/drafts/kept").expect("read");
    assert!(
        store_memory(
            &mut kept,
            &bundle,
            "drafts",
            Some("memory/drafts/kept"),
            Some(&conn)
        )
        .is_err()
    );
    assert!(
        bundle.root.join("memory/drafts/kept.md").exists(),
        "a same-tier re-store keeps the existing file"
    );
}

#[test]
fn forgetting_a_successor_restores_its_predecessor_and_moves_rekey_links() {
    let (_bundle_dir, bundle) = scratch_bundle("supersede");
    write_memory(
        &bundle,
        "memory/tribal/old-a",
        "old",
        "body\n",
        &[
            ("memory_tier", ys("tribal")),
            ("memory_is_latest", Yaml::Boolean(false)),
            ("memory_superseded_by", ys("memory/tribal/succ-new")),
        ],
    );
    write_memory(
        &bundle,
        "memory/tribal/succ-new",
        "new",
        "body\n",
        &[
            ("memory_tier", ys("tribal")),
            (
                "memory_supersedes",
                Yaml::Array(vec![ys("memory/tribal/old-a")]),
            ),
        ],
    );

    let moved = demote_memory(&bundle, "memory/tribal/succ-new", "drafts", None)
        .expect("demote")
        .expect("moved");
    let old = bundle.read_concept("memory/tribal/old-a").expect("read");
    assert_eq!(
        old.ext_str("memory_superseded_by"),
        Some(moved.as_str()),
        "a tier move re-keys the supersede link"
    );

    assert!(delete_memory(&bundle, &moved, None).expect("forget"));
    let old = bundle.read_concept("memory/tribal/old-a").expect("read");
    assert_eq!(old.ext_bool("memory_is_latest"), Some(true));
    assert!(old.ext_str("memory_superseded_by").is_none());
}

#[test]
fn purge_ages_from_the_archive_date() {
    let (_bundle_dir, bundle) = scratch_bundle("purge");
    let created = days_ago(200);
    let exts = |history: Yaml| {
        vec![
            ("memory_tier", ys("archived")),
            ("promotion_history", history),
        ]
    };
    write_memory(
        &bundle,
        "memory/archived/fresh-archive",
        "fresh",
        "body\n",
        &exts(history(&[
            (&created, "captured"),
            (&days_ago(0), "archived"),
        ])),
    );
    write_memory(
        &bundle,
        "memory/archived/old-archive",
        "old",
        "body\n",
        &exts(history(&[
            (&created, "captured"),
            (&days_ago(200), "archived"),
        ])),
    );
    // No `archived` entry: the file mtime is the fallback.
    write_memory(
        &bundle,
        "memory/archived/no-entry",
        "no entry",
        "body\n",
        &[("memory_tier", ys("archived"))],
    );
    for cid in [
        "memory/archived/fresh-archive",
        "memory/archived/old-archive",
        "memory/archived/no-entry",
    ] {
        backdate(&bundle, cid, &created);
    }
    write_memory(
        &bundle,
        "memory/raw/expired",
        "expired",
        "body\n",
        &[("memory_tier", ys("raw"))],
    );
    backdate(&bundle, "memory/raw/expired", &days_ago(30));
    let (expired, _) = decay(&bundle, 7, 90, None).expect("decay");
    assert_eq!(expired, 1);

    let purged = purge_archived(&bundle, 90, None).expect("purge");
    assert_eq!(
        purged, 1,
        "only the memory archived long ago is purge-eligible"
    );
    assert!(
        bundle
            .root
            .join("memory/archived/fresh-archive.md")
            .exists()
    );
    assert!(bundle.root.join("memory/archived/no-entry.md").exists());
    assert!(!bundle.root.join("memory/archived/old-archive.md").exists());
    let decayed = bundle
        .list_concepts(Some("memory/archived"))
        .into_iter()
        .find_map(|cid| bundle.read_concept(&cid).ok())
        .filter(|c| c.title.as_deref() == Some("expired"))
        .expect("the decayed memory is archived");
    assert_eq!(
        promotion_actions(&bundle, &rel_cid(&bundle, &decayed.concept_id)).last(),
        Some(&"archived".to_string()),
        "a move into memory/archived records the archive date"
    );
}

#[test]
fn strip_private_data_redacts_common_credential_shapes() {
    let secrets = [
        "wJalrXUtnFEMI",
        "hunter2",
        "battery staple",
        "dXNlcjpwYXNz",
        "MIIEow",
        "never closed",
        "abcdefghijklmnopqrst",
    ];
    let pem_begin = "-----BEGIN";
    let pem_end = "-----END";
    let cases = [
        "AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".to_string(),
        "SECRET_KEY=abcdefghijklmnopqrst".to_string(),
        "PRIVATE_KEY=abcdefghijklmnopqrst".to_string(),
        "api-key=abcdefghijklmnopqrst".to_string(),
        "access_token=abcdefghijklmnopqrst".to_string(),
        "export PASSWORD=hunter2".to_string(),
        "password: \"correct horse battery staple\"".to_string(),
        "Authorization: Basic dXNlcjpwYXNz".to_string(),
        format!("{pem_begin} RSA PRIVATE KEY-----\nMIIEow\n{pem_end} RSA PRIVATE KEY-----"),
        format!("{pem_begin} PRIVATE KEY-----\nMIIEow\ntruncated"),
        "token: \"short\"\n<private>\nnever closed".to_string(),
        r#"TOKEN=\"abcdefghijklmnopqrst\""#.to_string(),
        r#"{"api_key": "abcdefghijklmnopqrst"}"#.to_string(),
        r#"{\"api_key\": \"abcdefghijklmnopqrst\"}"#.to_string(),
        r#"{"SECRET_KEY": "abcdefghijklmnopqrst"}"#.to_string(),
        r#"{"password": "hunter2"}"#.to_string(),
        r#"{\"password\": \"hunter2\"}"#.to_string(),
        r#"{"authorization": "Bearer dXNlcjpwYXNz"}"#.to_string(),
    ];
    for text in &cases {
        let out = strip_private_data(text);
        for secret in secrets {
            assert!(!out.contains(secret), "{text:?} -> {out}");
        }
        assert!(out.contains("[REDACTED"), "{text:?} -> {out}");
    }
    // Every credentialed URI in one string loses its credentials.
    assert_eq!(
        strip_private_data(
            "primary postgres://app:hunter2@db.internal:5432/app \
                 replica https://app:hunter2@wiki.internal/x"
        ),
        "primary postgres://[REDACTED_SECRET]@db.internal:5432/app \
             replica https://[REDACTED_SECRET]@wiki.internal/x"
    );
    // Ordinary prose survives the scrub byte for byte.
    let prose = [
        "To reset a password: run `passwd user`",
        "The DB password: stored in the vault",
        "Cache key=orders_by_customer_id_v2",
        "ssh key: /home/alice/.ssh/id_ed25519.pub",
        "Set key: value pairs in the config; the token refresh flow lives in `auth.rs`.",
        r#""token": refresh flow lives in auth.rs"#,
        "'secret': kept in the vault",
    ];
    for text in prose {
        assert_eq!(
            strip_private_data(text),
            *text,
            "prose must survive: {text:?}"
        );
    }
    // Bare keyword assignments of 20+ secret chars are redacted.
    for text in [
        "token: color.text.primary.muted",
        "auth=oauth2_token_provider_default_impl",
    ] {
        let out = strip_private_data(text);
        assert!(
            out.contains("[REDACTED_SECRET]") && out != text,
            "{text:?} -> {out}"
        );
    }
}

#[test]
fn strip_private_data_counted_counts_each_pass_once() {
    let text = "<private>plan details</private>\n\
                primary postgres://app:hunter2@db.internal:5432/app\n\
                api_key=abcdefghijklmnopqrst\n\
                plain line\n";
    let (counted, counts) = strip_private_data_counted(text);
    assert_eq!(counted, strip_private_data(text));
    assert_eq!(counts.private_blocks, 1);
    assert_eq!(counts.secrets, 2);
    assert_eq!(counts.total(), counts.private_blocks + counts.secrets);
    assert_eq!(
        counted,
        "[REDACTED]\n\
         primary postgres://[REDACTED_SECRET]@db.internal:5432/app\n\
         [REDACTED_SECRET]\n\
         plain line\n"
    );
    let (clean, counts) = strip_private_data_counted("nothing secret here");
    assert_eq!(clean, "nothing secret here");
    assert_eq!(counts, RedactionCounts::default());
}

#[test]
fn strip_private_data_reaches_every_alternative_of_every_pattern() {
    fn check(input: &str, expected: &str, private_blocks: usize, secrets: usize) {
        let counts = RedactionCounts {
            private_blocks,
            secrets,
        };
        assert_eq!(
            strip_private_data_counted(input),
            (expected.to_string(), counts),
            "{input}"
        );
    }
    let x = |n: usize| "x".repeat(n);
    let long = x(24);
    // The inner `=` keeps the value too short for the plain keyword pattern.
    let split = format!("{}={}", x(10), x(10));

    for tag in ["private", "PRIVATE", "PriVate"] {
        let closed = format!("before <{tag}>hidden</{tag}> after");
        check(&closed, "before [REDACTED] after", 1, 0);
        check(
            &format!("before <{tag}>hidden after"),
            "before [REDACTED]",
            1,
            0,
        );
    }

    for scheme in [
        "postgres",
        "postgresql",
        "mysql",
        "mariadb",
        "redis",
        "rediss",
        "mongodb",
        "mongodb+srv",
        "amqp",
        "amqps",
        "http",
        "https",
        "ftp",
        "ftps",
        "HTTPS",
        "MySql",
        "po\u{17f}tgres",
    ] {
        check(
            &format!("before {scheme}://user:{}@host after", x(8)),
            &format!("before {scheme}://[REDACTED_SECRET]@host after"),
            0,
            1,
        );
    }

    let mut secrets = Vec::new();
    for keyword in [
        "api_key",
        "api-key",
        "apikey",
        "secret",
        "token",
        "password",
        "credential",
        "auth",
        "SECRET",
        "Api-Key",
        "\u{17f}ecret",
        "to\u{212a}en",
    ] {
        secrets.push(format!("{keyword}: {long}"));
    }
    for keyword in ["secret", "token", "credential", "auth", "apikey"] {
        secrets.push(format!("{keyword}={long}"));
    }

    for name in [
        "my_key",
        "my-key",
        "My_Key",
        "my_\u{212a}ey",
        "my_passwd",
        "my_pwd",
        "DBKEY",
        "DBPASSWD",
        "DBPWD",
    ] {
        secrets.push(format!("{name}={long}"));
    }
    for name in [
        "my_secret",
        "my_token",
        "my_password",
        "MY_\u{17f}ECRET",
        "DBSECRET",
        "DBTOKEN",
        "DBPASSWORD",
    ] {
        secrets.push(format!("{name}={split}"));
    }

    let short = x(8);
    for keyword in [
        "password",
        "passwd",
        "pwd",
        "PWD",
        "PassWord",
        "pa\u{17f}\u{17f}wd",
    ] {
        secrets.push(format!("{keyword}={short}"));
        secrets.push(format!("{keyword}=\"{short}\""));
        secrets.push(format!("{keyword}='{short}'"));
        secrets.push(format!("{keyword}: \"{short}\""));
        secrets.push(format!("{keyword}: '{short}'"));
    }

    for header in ["authorization", "Proxy-Authorization", "AUTHORIZATION"] {
        for scheme in ["Basic", "bearer", "DIGEST"] {
            secrets.push(format!("{header}: {scheme} {short}"));
            secrets.push(format!("{header}={scheme} {short}"));
        }
    }

    for bearer in ["Bearer", "bearer", "BEARER"] {
        secrets.push(format!("{bearer} {long}"));
    }

    // The `sk-` pattern also covers `sk-proj-` and `sk-ant-`, so no text isolates those two.
    for prefix in [
        "sk-",
        "pk-",
        "rk-",
        "ak-",
        "SK-",
        "Pk-",
        "\u{17f}k-",
        "s\u{212a}-",
        "sk-proj-",
        "sk-ant-",
    ] {
        secrets.push(format!("{prefix}{long}"));
    }

    for (prefix, length) in [
        ("ghp_", 36),
        ("ghu_", 36),
        ("ghs_", 36),
        ("GHP_", 36),
        ("gh\u{17f}_", 36),
        ("github_pat_", 22),
        ("xoxb-", 10),
        ("XOXB-", 10),
        ("AKIA", 16),
        ("akia", 16),
        ("A\u{212a}IA", 16),
        ("AIza", 35),
        ("aiza", 35),
        ("npm_", 36),
        ("NPM_", 36),
        ("glpat-", 20),
        ("GlPat-", 20),
        ("dop_v1_", 64),
        ("DOP_V1_", 64),
    ] {
        secrets.push(format!("{prefix}{}", x(length)));
    }

    let part = x(10);
    for header in ["eyJ", "EYJ"] {
        secrets.push(format!("{header}{part}.{part}.{part}"));
    }

    let dashes = "-".repeat(5);
    for kind in ["PRIVATE KEY", "RSA PRIVATE KEY", "private key"] {
        secrets.push(format!(
            "{dashes}BEGIN {kind}{dashes}\n{long}\n{dashes}END {kind}{dashes}"
        ));
    }

    for secret in &secrets {
        check(
            &format!("before {secret} after"),
            "before [REDACTED_SECRET] after",
            0,
            1,
        );
    }

    let unclosed = format!("before {dashes}BEGIN PRIVATE KEY{dashes}\n{long} after");
    check(&unclosed, "before [REDACTED_SECRET]", 0, 1);

    for (name, value) in [("my_key", &long), ("my_secret", &split)] {
        for assign in [":", "="] {
            check(
                &format!("before \"{name}\"{assign} {value} after"),
                "before \"[REDACTED_SECRET] after",
                0,
                1,
            );
        }
    }

    let harmless = format!(
        "key: secret: token: password: passwd: pwd: credential: auth: authorization: none = \
         bearer of news, http://host/a@b {dashes}begin, private key{dashes} sk-proj- sk-ant- \
         sk- pk- rk- ak- ghp_ ghu_ ghs_ github_pat_ xoxb- akia aiza eyj. npm_ glpat- dop_v1_"
    );
    check(&harmless, &harmless, 0, 0);
}

#[test]
fn search_scored_skips_document_pages_unless_the_prefix_asks() {
    let (_bundle_dir, bundle) = scratch_bundle("docs-guard");
    write_memory(&bundle, "notes/entry", "entry", "runway numbers", &[]);
    let mut page = Concept {
        type_: "Document".into(),
        title: Some("deploy guide".into()),
        concept_id: "wiki/documents/deploy-guide".into(),
        body: "runway numbers".into(),
        ..Default::default()
    };
    bundle.write_concept(&mut page).expect("write page");

    assert!(bundle.is_document_page("wiki/documents/deploy-guide"));
    assert!(!bundle.is_document_page("notes/entry"));

    let hits = bundle.search("runway", None).expect("search");
    assert_eq!(
        hits.iter()
            .map(|c| bundle.relativize_id(&c.concept_id))
            .collect::<Vec<_>>(),
        vec!["notes/entry".to_string()],
        "a document page stays out of a whole-bundle search"
    );
    let asked = bundle
        .search_scored("runway", Some(DOCUMENT_PAGES_PREFIX), None)
        .expect("search");
    assert_eq!(
        asked
            .iter()
            .map(|(_, c)| bundle.relativize_id(&c.concept_id))
            .collect::<Vec<_>>(),
        vec!["wiki/documents/deploy-guide".to_string()]
    );
}

#[test]
fn validate_paths_stale_skips_document_pages() {
    let (_bundle_dir, bundle) = scratch_bundle("docs-stale");
    write_memory(&bundle, "notes/entry", "entry", "Cites `DeadSym`.\n", &[]);
    let mut page = Concept {
        type_: "Document".into(),
        title: Some("deploy guide".into()),
        concept_id: "wiki/documents/deploy-guide".into(),
        body: "Cites `DeadSym` too.\n".to_string(),
        ..Default::default()
    };
    bundle.write_concept(&mut page).expect("write page");
    let conn = Connection::open_in_memory().expect("mem db");
    let stale = validate_paths_stale(&conn, &bundle);
    assert_eq!(stale.len(), 1, "only the notes concept is judged");
    assert_eq!(stale[0].concept_id, "notes/entry");
}

#[test]
fn session_bookkeeping_triage_needs_a_branch_context() {
    let tool_input = r#"Tool failure: Edit
Input: {"file_path":"docs/cli-reference.md","old_string":"a","new_string":"b"}"#;
    assert!(
        !is_session_bookkeeping("Tool failure: Edit", tool_input),
        "a docs/ path inside tool input is not a branch"
    );
    for (title, body) in [
        ("Updated docs/README", "see docs/guide.md and spec/design"),
        ("notes on docs/guide.md", ""),
        ("last commit docs/guide.md", ""),
    ] {
        assert!(
            !is_session_bookkeeping(title, body),
            "a path is not a branch: {title:?} / {body:?}"
        );
    }
    for (title, body) in [
        ("Merged on branch feat/payment-flow", ""),
        ("checkout fix/login-bug", ""),
        ("rebased onto fix/login", ""),
        ("PR feat/payment-flow", ""),
        ("T123 done", "3 tasks complete"),
        ("", "2026-01-01 4 commits"),
    ] {
        assert!(is_session_bookkeeping(title, body), "{title:?} / {body:?}");
    }
}

#[test]
fn non_finite_confidence_is_rejected() {
    for confidence in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(
            create_memory(
                "decision", "t", "b", None, confidence, None, None, None, None, None
            )
            .is_err(),
            "confidence {confidence} must be refused"
        );
    }
    let clamped = create_memory(
        "decision", "t", "b", None, 1.5, None, None, None, None, None,
    )
    .expect("finite confidence");
    assert_eq!(clamped.ext_f64("memory_score"), Some(1.0));
}

#[test]
fn tier_metadata_follows_the_stored_tier() {
    let (_bundle_dir, bundle) = scratch_bundle("tiermeta");
    let conn = memory_conn();
    let captured = capture_memory(
        &conn,
        &bundle,
        "decision",
        "Use widget",
        "no refs here",
        None,
        0.7,
        None,
        None,
        None,
    )
    .expect("capture");
    assert!(
        captured.path.starts_with("memory/drafts/"),
        "{}",
        captured.path
    );
    let stored = bundle.read_concept(&captured.path).expect("read");
    assert_eq!(stored.ext_str("memory_tier"), Some("drafts"));
    assert_eq!(stored.type_, "Draft-decision");
    assert_eq!(stored.ext_str("memory_status"), Some("draft"));
    let Some(Yaml::Array(items)) = stored.ext("promotion_history") else {
        panic!("history");
    };
    assert_eq!(
        match &items[0] {
            Yaml::Hash(h) => str_of(h.get(&ys("tier"))),
            other => panic!("{other:?}"),
        },
        Some("drafts".to_string())
    );

    let raw = demote_memory(&bundle, &captured.path, "raw", None)
        .expect("demote")
        .expect("moved");
    let moved = bundle.read_concept(&raw).expect("read");
    assert_eq!(moved.type_, "Raw-decision");
    assert_eq!(moved.ext_str("memory_status"), Some("raw"));
}

#[test]
fn capture_and_evolve_persist_their_history_entries() {
    let (_bundle_dir, bundle) = scratch_bundle("history");
    let conn = memory_conn();
    let first = capture_memory(
        &conn,
        &bundle,
        "decision",
        "history probe",
        "body",
        None,
        0.7,
        None,
        None,
        None,
    )
    .expect("capture");
    let second = capture_memory(
        &conn,
        &bundle,
        "decision",
        "history probe v2",
        "body",
        None,
        0.7,
        None,
        None,
        Some(&first.path),
    )
    .expect("supersede");
    assert_eq!(
        promotion_actions(&bundle, &second.path),
        vec!["captured", "supersede"]
    );
    let evolved = evolve_memory(&conn, &bundle, &second.path, None, Some("revised body"))
        .expect("evolve")
        .expect("evolved");
    assert_eq!(
        promotion_actions(&bundle, &evolved.path),
        vec!["captured", "evolve"]
    );
}

#[test]
fn consolidate_links_sources_and_moves_their_refs() {
    let (_bundle_dir, bundle) = scratch_bundle("consolidate-links");
    let conn = memory_conn();
    write_memory(
        &bundle,
        "memory/raw/one",
        "deploy steps",
        "First body.\n",
        &[
            ("memory_tier", ys("raw")),
            ("memory_score", Yaml::Real("0.2".into())),
        ],
    );
    write_memory(
        &bundle,
        "memory/raw/two",
        "Deploy Steps",
        "Second body.\n",
        &[
            ("memory_tier", ys("raw")),
            ("memory_score", Yaml::Real("0.4".into())),
        ],
    );
    record_references_batch(
        &conn,
        &[("memory/raw/one".to_string(), "ctx".to_string())],
        "s0",
    );

    consolidate_memories(&bundle, Some(&conn)).expect("consolidate");

    let unified = bundle
        .list_concepts(Some("memory/tribal"))
        .into_iter()
        .find_map(|cid| bundle.read_concept(&cid).ok())
        .expect("unified");
    assert_eq!(
        unified.ext_f64("memory_score"),
        Some(0.4),
        "the best source score carries over"
    );
    assert_eq!(unified.ext_str("memory_status"), Some("tribal"));
    let unified_id = rel_cid(&bundle, &unified.concept_id);
    let Some(Yaml::Array(sources)) = unified.ext("consolidated_from") else {
        panic!("consolidated_from");
    };
    assert_eq!(sources.len(), 2);
    for id in sources {
        let id = str_of(Some(id)).expect("id");
        let source = bundle
            .read_concept(&id)
            .unwrap_or_else(|e| panic!("dangling consolidated_from {id}: {e}"));
        assert!(id.starts_with("memory/archived/"), "{id}");
        assert_eq!(
            source.ext_str("memory_superseded_by"),
            Some(unified_id.as_str())
        );
        assert_eq!(source.ext_bool("memory_is_latest"), Some(false));
    }
    let carried: i64 = scalar(
        &conn,
        "SELECT COUNT(*) FROM memory_refs WHERE memory_path LIKE 'memory/archived/%'",
        rusqlite::params![],
    );
    assert_eq!(carried, 1, "source refs follow the archived sources");
}

#[test]
fn delete_memory_takes_the_bundle_lock() {
    let (_bundle_dir, bundle) = scratch_bundle("forgetlock");
    write_memory(
        &bundle,
        "memory/tribal/locked",
        "locked",
        "body\n",
        &[("memory_tier", ys("tribal"))],
    );
    let file = bundle.root.join("memory/tribal/locked.md");
    let guard = bundle.lock().expect("hold the lock");
    let (tx, rx) = std::sync::mpsc::channel();
    let other = Bundle::new(bundle.root.clone());
    std::thread::spawn(move || {
        tx.send(delete_memory(&other, "memory/tribal/locked", None))
            .expect("send");
    });
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(
        file.exists(),
        "a concurrent forget must wait for the bundle lock"
    );
    drop(guard);
    assert!(
        rx.recv_timeout(std::time::Duration::from_secs(20))
            .expect("forget finished")
            .expect("forget")
    );
    assert!(!file.exists());
}

#[test]
fn semantic_memory_search_skips_non_memory_concepts() {
    use crate::tools_search::{floats_to_blob, hash_vec};

    let (_bundle_dir, bundle) = scratch_bundle("semns");
    let _pin = EmbedEnvPin::new(Some("hash"), &bundle.root);
    write_memory(
        &bundle,
        "compass/promoted-semantic",
        "promoted semantic probe",
        "semantic probe text\n",
        &[("memory_status", ys("canonical"))],
    );
    let conn = memory_conn();
    let chunk = "promoted semantic probe semantic probe text";
    let floats: Vec<f32> = hash_vec(chunk).iter().map(|v| *v as f32).collect();
    conn.execute(
        "INSERT INTO memory_embeddings VALUES (?1, 0, ?2, ?3, ?4, ?5, NULL)",
        rusqlite::params![
            "compass/promoted-semantic",
            semantic_env().model,
            floats.len() as i64,
            floats_to_blob(&floats),
            chunk
        ],
    )
    .expect("embedding row");

    let hits =
        search_memory(&conn, &bundle, "semantic probe", None, None, false, None).expect("search");
    let ids: Vec<String> = hits
        .iter()
        .map(|c| rel_cid(&bundle, &c.concept_id))
        .collect();
    assert!(
        ids.is_empty(),
        "a promoted concept is not a memory: {ids:?}"
    );
}

#[test]
fn rank_memories_keeps_both_lists_and_their_fused_scores() {
    use crate::tools_search::{embed_query, floats_to_blob, hash_vec};

    let (_bundle_dir, bundle) = scratch_bundle("rankmem");
    let _pin = EmbedEnvPin::new(Some("hash"), &bundle.root);
    let tribal = [("memory_tier", ys("tribal"))];
    write_memory(
        &bundle,
        "memory/tribal/both",
        "ledger rollback",
        "body\n",
        &tribal,
    );
    write_memory(
        &bundle,
        "memory/tribal/vector-only",
        "unrelated title",
        "body\n",
        &tribal,
    );
    let conn = memory_conn();
    let env = semantic_env();
    for (cid, chunk) in [
        ("memory/tribal/vector-only", "ledger"),
        ("memory/tribal/both", "ledger rollback"),
    ] {
        let floats: Vec<f32> = hash_vec(chunk).iter().map(|v| *v as f32).collect();
        conn.execute(
            "INSERT INTO memory_embeddings VALUES (?1, 0, ?2, ?3, ?4, ?5, NULL)",
            rusqlite::params![
                cid,
                env.model,
                floats.len() as i64,
                floats_to_blob(&floats),
                chunk
            ],
        )
        .expect("embedding row");
    }
    let (q_blob, q_dim) = embed_query(&env, "ledger").expect("hash embed");

    let ranked = rank_memories(
        &conn,
        &bundle,
        "ledger",
        &env,
        Some((&q_blob, q_dim)),
        MemoryFilter::default(),
        50,
    )
    .expect("rank");
    let rel = |ids: &[String]| -> Vec<String> { ids.iter().map(|c| rel_cid(&bundle, c)).collect() };
    assert_eq!(rel(&ranked.keyword), ["memory/tribal/both"]);
    assert_eq!(
        rel(&ranked.vector),
        ["memory/tribal/vector-only", "memory/tribal/both"]
    );
    let scored: Vec<(String, f64)> = ranked
        .scored
        .iter()
        .map(|(c, s)| (rel_cid(&bundle, &c.concept_id), *s))
        .collect();
    assert_eq!(scored.len(), 2, "{scored:?}");
    assert_eq!(scored[0].0, "memory/tribal/both");
    assert!(
        (scored[0].1 - (1.0 / 61.0 + 1.0 / 62.0)).abs() < 1e-12,
        "{scored:?}"
    );
    assert_eq!(scored[1].0, "memory/tribal/vector-only");
    assert!((scored[1].1 - 1.0 / 61.0).abs() < 1e-12, "{scored:?}");
    assert_eq!(ranked.scored[0].0.ext_str("provenance"), Some("fused"));

    let keyword_only = rank_memories(
        &conn,
        &bundle,
        "ledger",
        &env,
        None,
        MemoryFilter::default(),
        50,
    )
    .expect("keyword rank");
    assert!(keyword_only.vector.is_empty());
    let recorded: i64 = scalar(
        &conn,
        "SELECT COUNT(*) FROM memory_refs",
        rusqlite::params![],
    );
    assert_eq!(recorded, 0, "ranking never records a recall reference");
}

#[test]
fn vector_knowledge_docs_ranks_past_the_legacy_pool_under_the_given_env() {
    use crate::tools_search::{embed_query, floats_to_blob, hash_vec};

    let (_bundle_dir, bundle) = scratch_bundle("kn-vec");
    let _pin = EmbedEnvPin::new(Some("hash"), &bundle.root);
    let conn = Connection::open_in_memory().expect("mem db");
    conn.execute_batch(
        "CREATE TABLE knowledge_embeddings (doc_id TEXT NOT NULL, chunk_index INTEGER NOT NULL,
                 model TEXT NOT NULL, dim INTEGER NOT NULL, vec BLOB NOT NULL, chunk TEXT NOT NULL,
                 embedded_at TEXT, PRIMARY KEY (doc_id, chunk_index, model));",
    )
    .expect("schema");
    let env = semantic_env();
    assert!(!knowledge_vectors_exist(&conn, &env));
    for n in 0..10 {
        let cid = add_test_doc(&bundle, &format!("Settlement {n}"), "ledger", "spec");
        let chunk = format!("ledger settlement {n}");
        let floats: Vec<f32> = hash_vec(&chunk).iter().map(|v| *v as f32).collect();
        conn.execute(
            "INSERT INTO knowledge_embeddings VALUES (?1, 0, ?2, ?3, ?4, ?5, NULL)",
            rusqlite::params![
                cid,
                env.model,
                floats.len() as i64,
                floats_to_blob(&floats),
                chunk
            ],
        )
        .expect("embedding row");
    }
    assert!(knowledge_vectors_exist(&conn, &env));
    let (q_blob, q_dim) = embed_query(&env, "ledger").expect("hash embed");

    let hits = vector_knowledge_docs(&conn, &bundle, &env, (&q_blob, q_dim), 0.1, 50);
    assert_eq!(hits.len(), 10, "{hits:?}");
    assert!(
        hits.windows(2).all(|w| w[0].score >= w[1].score),
        "{hits:?}"
    );
    assert!(hits.iter().all(|h| h.provenance == "semantic"), "{hits:?}");
}

#[test]
fn flow_coverage_key_uses_the_resolved_symbol() {
    let conn = compass_conn();
    conn.execute_batch(
        "INSERT INTO repos VALUES ('ra', '/x/ra');
             INSERT INTO files VALUES (1, 'ra', 'src/graph.rs');
             INSERT INTO symbols VALUES ('s1', 1, 'find_definition', 'function',
                 'rust.crates.cairn-query.src.graph.find_definition', 1);
             ALTER TABLE symbols ADD COLUMN line_end INTEGER;",
    )
    .expect("seed");
    let facts = FlowFacts::default();
    let key = |entry: &str, entry_id: Option<&str>| {
        flow_coverage_key(&conn, entry, entry_id, &facts).expect("coverage key")
    };
    assert_eq!(
        key("rust.crates.cairn-query.src.graph.find_definition", None),
        "find_definition",
        "a qualified entry keys by the resolved bare name"
    );
    assert_eq!(key("find_def", None), "find_definition");
    assert_eq!(key("whatever", Some("s1")), "find_definition");
}

#[test]
fn generate_compass_rejects_a_module_without_symbols() {
    let conn = compass_conn();
    conn.execute_batch(
        "INSERT INTO repos VALUES ('ra', '/x/ra');
             INSERT INTO files VALUES (1, 'ra', 'app/mod/a.py');
             INSERT INTO symbols VALUES ('s1', 1, 'sym1', 'function', 'sym1', 1);",
    )
    .expect("seed");
    let (_bundle_dir, bundle) = scratch_bundle("emptymod");
    let err = generate_compass(&conn, &bundle, "no/such/module", None).expect_err("no symbols");
    assert_eq!(err.0, "no symbols found for module 'no/such/module'");
    let err = gather_module_facts(&conn, "no/such/module", None)
        .err()
        .expect("no symbols is an error");
    assert_eq!(err.0, "no symbols found for module 'no/such/module'");
    assert!(bundle.list_concepts(Some("compass/")).is_empty());
}

#[test]
fn source_basenames_are_file_refs() {
    let body = "`graph.rs` (`src/graph.rs`), `main.go`, `a.hpp`, `build.kts`, \
                    `Widget.swift`, `Cargo.toml`, `AGENTS.md`, `config.yaml`, `helper()`";
    assert_eq!(
        extract_file_refs(body),
        vec![
            "graph.rs",
            "src/graph.rs",
            "main.go",
            "a.hpp",
            "build.kts",
            "Widget.swift",
            "Cargo.toml",
            "AGENTS.md",
            "config.yaml",
        ]
    );
    assert_eq!(extract_symbol_refs(body), vec!["helper()"]);

    let conn = memory_conn();
    conn.execute_batch(
        "INSERT INTO files VALUES ('r1', 'src/graph.rs');
             INSERT INTO files VALUES ('r1', 'Cargo.toml');
             INSERT INTO files VALUES ('r1', 'AGENTS.md');
             INSERT INTO files VALUES ('r1', 'config.yaml');",
    )
    .expect("seed");
    let concept = Concept {
        type_: "Compass".into(),
        concept_id: "compass/src-graph".into(),
        body: "# Notes\n\n`graph.rs`, `Cargo.toml`, `AGENTS.md`, `config.yaml` and `ghost.rs`\n"
            .into(),
        ..Default::default()
    };
    let result = critic_concept(&concept, &conn).expect("critic");
    assert!(
        result
            .errors
            .iter()
            .any(|e| e == "Hallucinated/unresolved file path: ghost.rs"),
        "{}",
        critic_brief(&result)
    );
    assert!(
        !result
            .warnings
            .iter()
            .any(|w| w.contains("Unknown symbol reference")),
        "an indexed source basename is not a symbol: {:?}",
        result.warnings
    );
}

#[test]
fn resolve_module_strips_a_dot_slash_prefix() {
    let conn = compass_conn();
    conn.execute_batch(
        "INSERT INTO repos VALUES ('ra', '.');
             INSERT INTO files VALUES (1, 'ra', 'app/mod/a.py');
             INSERT INTO symbols VALUES ('s1', 1, 'sym1', 'function', 'sym1', 1);",
    )
    .expect("seed");
    let (repo, module) = resolve_module(&conn, "./app/mod", None).expect("resolve");
    assert_eq!((repo.as_deref(), module.as_str()), (Some("ra"), "app/mod"));
    let symbols = symbols_in_module(&conn, &module, repo.as_deref()).expect("symbols");
    assert_eq!(symbols.len(), 1, "`./` must not defeat the module match");
    let (repo, module) = resolve_module(&conn, "./app/mod", Some("ra")).expect("explicit repo");
    assert_eq!((repo.as_deref(), module.as_str()), (Some("ra"), "app/mod"));

    let (_bundle_dir, bundle) = scratch_bundle("dotslash");
    let concept = generate_compass(&conn, &bundle, "./app/mod", None).expect("generate");
    assert_eq!(concept.concept_id, "compass/app-mod");
}

#[test]
fn critic_names_the_missing_sections_on_a_quality_failure() {
    let conn = memory_conn();
    let concept = Concept {
        type_: "Wiki-Article".into(),
        concept_id: "wiki/pages/p".into(),
        body: "# Title\n\nBody text.\n".into(),
        ..Default::default()
    };
    let result =
        critic_concept_opts(&concept, &conn, Some(&["## Sources"]), false).expect("critic");
    assert!(!result.passed);
    assert_eq!(
        result.errors,
        vec!["Missing required section(s): ## Sources".to_string()]
    );
}

#[test]
fn critic_section_vocabulary_follows_the_concept_type() {
    let conn = memory_conn();
    conn.execute_batch("INSERT INTO files VALUES ('r1', 'docs/refund.md');")
        .expect("seed");
    let concept = |type_: &str, body: &str, exts: Vec<(String, Yaml)>| Concept {
        type_: type_.into(),
        concept_id: "x/y".into(),
        body: body.into(),
        extensions: exts,
        ..Default::default()
    };
    let doc = critic_concept(
        &concept(
            "Knowledge-business-rule",
            "Refunds follow `docs/refund.md`.\n",
            Vec::new(),
        ),
        &conn,
    )
    .expect("critic");
    assert!(
        doc.passed,
        "a knowledge document passes on its refs: {}",
        critic_brief(&doc)
    );
    assert_eq!(doc.quality_score, 1.0);
    let wiki = critic_concept(
        &concept(
            "Wiki-Article",
            "# Refunds\n\n## Sources\n- `docs/refund.md`\n",
            Vec::new(),
        ),
        &conn,
    )
    .expect("critic");
    assert!(wiki.passed, "{}", critic_brief(&wiki));
    let promoted = critic_concept(
        &concept(
            "Compass",
            "Refunds follow `docs/refund.md`.\n",
            vec![("memory_type".to_string(), ys("decision"))],
        ),
        &conn,
    )
    .expect("critic");
    assert!(
        promoted.passed,
        "a promoted memory has no guide headings: {}",
        critic_brief(&promoted)
    );
    let guide = critic_concept(&concept("Compass", "# Notes\n\nprose\n", Vec::new()), &conn)
        .expect("critic");
    assert!(!guide.passed);
    assert!(
        guide
            .errors
            .iter()
            .any(|e| e.starts_with("Missing required section(s): # What Does This Module Do?")),
        "{}",
        critic_brief(&guide)
    );
}

#[test]
fn add_document_scrubs_every_string_field() {
    let (_bundle_dir, bundle) = scratch_bundle("scrub");
    let secret_uri = "https://user:s3cr3t@confluence.corp/x".to_string();
    let id = add_document(
        &bundle,
        "Title",
        "ok",
        "spec",
        vec!["token=abcdefghijklmnopqrst".to_string()],
        vec!["password=hunter2".to_string()],
        vec![secret_uri.clone()],
        Some(&secret_uri),
        Some("owner"),
        Some("E-1"),
        Some(vec![WorkflowStep {
            name: Some("step".into()),
            description: Some("do".into()),
            symbol: Some("sym".into()),
            file: Some(secret_uri.clone()),
        }]),
        Some("desc"),
        "manual",
    )
    .expect("add");
    let rendered = get_document(&bundle, &id)
        .expect("read")
        .expect("doc")
        .to_markdown();
    for secret in ["s3cr3t", "abcdefghijklmnopqrst", "hunter2"] {
        assert!(
            !rendered.contains(secret),
            "{secret} survived the privacy filter:\n{rendered}"
        );
    }
}

#[test]
fn promoted_memory_ids_are_recognized_in_both_forms() {
    for id in [
        "compass/promoted-x-1a2b3c",
        "wiki/features/promoted-x-1a2b3c",
        "/store/.knowledge/compass/promoted-x-1a2b3c",
    ] {
        assert!(is_promoted_memory(id), "{id}");
    }
    for id in [
        "compass/rust-crates",
        "compass/promoted",
        "wiki/features/promoted",
        "memory/tribal/promoted-x",
    ] {
        assert!(!is_promoted_memory(id), "{id}");
    }
}

#[test]
fn promote_memory_rekeys_relinks_and_is_deletable() {
    let (_bundle_dir, bundle) = scratch_bundle("promote-rekey");
    let conn = memory_conn();
    write_memory(
        &bundle,
        "memory/tribal/older",
        "older",
        "body\n",
        &[
            ("memory_tier", ys("tribal")),
            ("memory_is_latest", Yaml::Boolean(false)),
            ("memory_superseded_by", ys("memory/tribal/newer")),
        ],
    );
    write_memory(
        &bundle,
        "memory/tribal/newer",
        "newer",
        "body\n",
        &[
            ("memory_tier", ys("tribal")),
            ("memory_type", ys("decision")),
            ("memory_supersedes", ys("memory/tribal/older")),
        ],
    );
    conn.execute(
        "INSERT INTO memory_refs (memory_path, session_id, context, referenced_at)
             VALUES ('memory/tribal/newer', 's1', 'ctx', '2026-01-01T00:00:00Z')",
        [],
    )
    .expect("ref row");
    conn.execute(
        "INSERT INTO memory_validity (concept_id, valid_from)
             VALUES ('memory/tribal/newer', '2026-01-01T00:00:00Z')",
        [],
    )
    .expect("validity row");

    let promoted = promote_memory(&bundle, "memory/tribal/newer", Some(&conn))
        .expect("promote")
        .expect("promoted id");
    assert!(promoted.starts_with("compass/promoted-"));

    let ref_path: String = scalar(
        &conn,
        "SELECT memory_path FROM memory_refs",
        rusqlite::params![],
    );
    assert_eq!(ref_path, promoted);
    let val_id: String = scalar(
        &conn,
        "SELECT concept_id FROM memory_validity",
        rusqlite::params![],
    );
    assert_eq!(val_id, promoted);
    let older = get_memory(&bundle, "memory/tribal/older")
        .expect("read older")
        .expect("older exists");
    assert_eq!(
        older.ext_str("memory_superseded_by"),
        Some(promoted.as_str())
    );

    assert!(
        delete_memory(&bundle, &promoted, Some(&conn)).expect("delete promoted"),
        "promoted memory ids are deletable"
    );
    assert!(!bundle.root.join(format!("{promoted}.md")).exists());
}

#[test]
fn disambiguated_doc_id_has_no_double_dash() {
    let (_bundle_dir, bundle) = scratch_bundle("doc-id-dash");
    // 60-char slug ends with a hyphen after truncation.
    let title_a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa b first";
    let title_b = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa b second";
    let id_a = resolve_doc_concept_id(&bundle, title_a, "guide", None).expect("id a");
    let mut c = Concept::from_text("", id_a.clone());
    c.type_ = "Guide".to_string();
    c.title = Some(title_a.to_string());
    bundle.write_concept(&mut c).expect("write a");
    let id_b = resolve_doc_concept_id(&bundle, title_b, "guide", None).expect("id b");
    assert_ne!(id_a, id_b);
    assert!(!id_b.contains("--"), "unexpected double dash in {id_b}");
}

fn add_test_doc(bundle: &Bundle, title: &str, body: &str, doc_type: &str) -> String {
    add_document(
        bundle,
        title,
        body,
        doc_type,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        None,
        None,
        None,
        None,
        None,
        "manual",
    )
    .expect("add test doc")
}

#[test]
fn single_token_knowledge_search_ranks_knowledge_namespace_and_reports_count() {
    let _embed_guard = crate::EMBED_ENV_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let (_bundle_dir, bundle) = scratch_bundle("single-tok-kn");
    for i in 0..15 {
        write_memory(
            &bundle,
            &format!("memory/tribal/noise-{i:02}"),
            "rollback rollback rollback",
            "rollback rollback rollback rollback\n",
            &[("memory_tier", ys("tribal"))],
        );
    }
    add_test_doc(
        &bundle,
        "Rollback guide",
        "Always verify rollback steps before rollback execution.",
        "spec",
    );
    let conn = Connection::open_in_memory().expect("mem db");
    let hits = search_knowledge_docs(&conn, &bundle, "rollback", 5).expect("search");
    assert_eq!(
        hits.len(),
        1,
        "memory concepts must not crowd out knowledge/"
    );
    assert_eq!(hits[0].concept_id, "knowledge/spec/rollback-guide");
    assert!(
        hits[0].score >= 3.0,
        "single-token hit score should reflect occurrence count, got {}",
        hits[0].score
    );
}

#[test]
fn lexical_knowledge_search_sorts_direct_and_expanded_hits_by_score() {
    let _embed_guard = crate::EMBED_ENV_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let (_bundle_dir, bundle) = scratch_bundle("lex-exp-sort");
    add_test_doc(&bundle, "Alpha Beta Primary", "alpha beta details", "spec");
    add_test_doc(&bundle, "Alpha Secondary", "beta details", "spec");
    for title in [
        "Unrelated Neighbor",
        "Older Neighbor",
        "Tag Neighbor",
        "Accepted Neighbor",
        "Named Neighbor",
    ] {
        add_test_doc(&bundle, title, "linked companion doc", "spec");
    }
    write_memory(
        &bundle,
        "memory/tribal/declared-neighbor",
        "companion",
        "companion\n",
        &[("memory_tier", ys("tribal"))],
    );

    let conn = Connection::open_in_memory().expect("mem db");
    conn.execute_batch(
        "CREATE TABLE knowledge_edges (doc_id TEXT, related_id TEXT, relation TEXT, \
                 kind TEXT, provenance TEXT, created_at REAL);",
    )
    .expect("schema");
    for (related, kind, provenance) in [
        ("knowledge/spec/unrelated-neighbor", "extracted", "declared"),
        (
            "knowledge/spec/older-neighbor",
            "extracted",
            "frontmatter:relates_to",
        ),
        ("knowledge/spec/tag-neighbor", "derived", "tag-overlap"),
        ("knowledge/spec/accepted-neighbor", "inferred", "accepted"),
        ("knowledge/spec/named-neighbor", "extracted", "entry id"),
        ("memory/tribal/declared-neighbor", "extracted", "declared"),
    ] {
        conn.execute(
            "INSERT INTO knowledge_edges VALUES \
                 ('knowledge/spec/alpha-beta-primary', ?1, 'relates-to', ?2, ?3, 1.0)",
            [related, kind, provenance],
        )
        .expect("edge");
    }

    let hits = search_knowledge_docs(&conn, &bundle, "alpha beta", 10).expect("search");
    assert_eq!(hits.len(), 4, "{hits:?}");
    assert!(
        hits.windows(2).all(|pair| pair[0].score >= pair[1].score),
        "hits must be strictly score-descending: {:?}",
        hits.iter()
            .map(|h| (&h.concept_id, h.score))
            .collect::<Vec<_>>()
    );
    assert_eq!(hits[1].concept_id, "knowledge/spec/alpha-secondary");
    assert_eq!(hits[2].concept_id, "knowledge/spec/older-neighbor");
    assert_eq!(hits[3].concept_id, "knowledge/spec/unrelated-neighbor");
}

#[test]
fn adding_a_document_again_keeps_its_accepted_links() {
    let (_bundle_dir, bundle) = scratch_bundle("readd-accepted");
    let cid = add_test_doc(&bundle, "Refund Policy", "Old body.", "spec");
    let mut old = bundle.read_concept(&cid).expect("read");
    set_ext(
        &mut old.extensions,
        "relates_to",
        Yaml::Array(vec![ys("knowledge/spec/declared-before")]),
    );
    accept_link(
        &mut old,
        "knowledge/spec/cancel-rules",
        "relates-to",
        "same money",
    );
    old.concept_id = cid.clone();
    bundle.write_concept(&mut old).expect("write");

    assert_eq!(
        add_test_doc(&bundle, "Refund Policy", "New body.", "spec"),
        cid
    );

    let new = bundle.read_concept(&cid).expect("read again");
    assert_eq!(new.body.trim(), "New body.");
    let links: Vec<[String; 3]> = normalize_relationships(new.ext("relates_to"))
        .iter()
        .map(|link| {
            ["concept_id", "kind", "reason"]
                .map(|key| hash_str(link, key).unwrap_or_default().to_string())
        })
        .collect();
    assert_eq!(
        links,
        [["knowledge/spec/cancel-rules", "inferred", "same money"].map(str::to_string)]
    );
}

#[test]
fn delete_document_removes_rows_before_unlink_and_drops_doc_link_tasks() {
    let (_bundle_dir, bundle) = scratch_bundle("del-doc-order");
    let cid_a = add_test_doc(&bundle, "Doc Alpha", "Alpha body.", "spec");
    let cid_b = add_test_doc(&bundle, "Doc Beta", "Beta body.", "spec");

    // Missing knowledge_embeddings table forces a DB delete failure: file must stay intact.
    let broken_conn = Connection::open_in_memory().expect("broken db");
    assert!(delete_document(&bundle, &cid_a, Some(&broken_conn), true).is_err());
    assert!(
        bundle.root.join(format!("{cid_a}.md")).exists(),
        "failed DB delete must not unlink the document file"
    );

    let conn = Connection::open_in_memory().expect("mem db");
    conn.execute_batch(
        "CREATE TABLE knowledge_embeddings (doc_id TEXT, chunk_index INTEGER, model TEXT, \
                 dim INTEGER, vec BLOB, chunk TEXT, embedded_at TEXT);
             CREATE TABLE knowledge_edges (doc_id TEXT, related_id TEXT, relation TEXT, \
                 kind TEXT, provenance TEXT, created_at REAL);
             CREATE TABLE knowledge_doc_refs (doc_id TEXT, ref_type TEXT, ref_value TEXT, \
                 verified INTEGER, sources TEXT);",
    )
    .expect("schema");
    conn.execute(
        "INSERT INTO knowledge_embeddings VALUES (?1, 0, 'hash-256-v1', 1, X'00', '', NULL)",
        rusqlite::params![cid_a],
    )
    .expect("emb");
    conn.execute(
        "INSERT INTO knowledge_edges VALUES (?1, ?2, 'relates-to', 'derived', 't', 1.0)",
        rusqlite::params![cid_a, cid_b],
    )
    .expect("edge");
    conn.execute(
        "INSERT INTO knowledge_doc_refs VALUES (?1, 'file', 'a.rs', 1, '[]')",
        rusqlite::params![cid_a],
    )
    .expect("ref");

    let mut facts = Hash::new();
    facts.insert(ys("members"), Yaml::Array(vec![ys(&cid_a), ys(&cid_b)]));
    let mut task = Concept {
        type_: "Task".into(),
        title: Some("doc-link".into()),
        status: Some("in-progress".into()),
        concept_id: "_tasks/dl-1".into(),
        extensions: vec![
            ("task_kind".into(), ys("doc-link")),
            ("facts".into(), Yaml::Hash(facts)),
        ],
        ..Default::default()
    };
    bundle.write_concept(&mut task).expect("task");
    let marker = bundle.root.join("_tasks/dl-1.claim");
    std::fs::write(&marker, "agent-1").expect("claim marker");

    assert!(delete_document(&bundle, &cid_a, Some(&conn), true).expect("delete"));
    assert!(!bundle.root.join(format!("{cid_a}.md")).exists());
    let emb_left: i64 = scalar(
        &conn,
        "SELECT COUNT(*) FROM knowledge_embeddings",
        rusqlite::params![],
    );
    let edge_left: i64 = scalar(
        &conn,
        "SELECT COUNT(*) FROM knowledge_edges",
        rusqlite::params![],
    );
    let ref_left: i64 = scalar(
        &conn,
        "SELECT COUNT(*) FROM knowledge_doc_refs",
        rusqlite::params![],
    );
    assert_eq!((emb_left, edge_left, ref_left), (0, 1, 1));
    let task_after = bundle.read_concept("_tasks/dl-1").expect("task after");
    assert_eq!(task_after.status.as_deref(), Some("dropped"));
    assert!(!marker.exists(), "claim marker should be removed on drop");
}

#[test]
fn dropping_doc_link_tasks_waits_for_the_bundle_lock() {
    let (_bundle_dir, bundle) = scratch_bundle("doclink-drop-lock");
    let mut facts = Hash::new();
    facts.insert(ys("members"), Yaml::Array(vec![ys("knowledge/spec/a")]));
    let mut task = Concept {
        type_: "Task".into(),
        title: Some("doc-link".into()),
        concept_id: "_tasks/dl-lock".into(),
        extensions: vec![
            ("task_kind".into(), ys("doc-link")),
            ("facts".into(), Yaml::Hash(facts)),
        ],
        ..Default::default()
    };
    bundle.write_concept(&mut task).expect("task");
    let status = || bundle.read_concept("_tasks/dl-lock").expect("task").status;

    let guard = bundle.lock().expect("hold the lock");
    let bundle_dir = bundle.root.clone();
    let worker = std::thread::spawn(move || {
        let b = Bundle::new(bundle_dir);
        drop_doc_link_tasks_for_member(&b, "knowledge/spec/a")
    });
    // the worker must wait at the lock boundary while the lock is held
    std::thread::sleep(std::time::Duration::from_millis(150));
    assert_eq!(
        status().as_deref(),
        None,
        "task dropped while another writer held the bundle lock"
    );
    drop(guard);
    worker.join().expect("worker").expect("drop under lock");
    assert_eq!(status().as_deref(), Some("dropped"));
    std::fs::remove_dir_all(&bundle.root).ok();
}

#[test]
fn frontmatter_roundtrip_preserves_multiline_empty_arrays_special_scalars_and_okf_version() {
    let mut facts = Hash::new();
    facts.insert(
        ys("previous_draft"),
        ys("# Heading\n\n  indented line\nsecond line\n"),
    );
    facts.insert(ys("empty_list"), Yaml::Array(Vec::new()));
    let original = Concept {
        type_: "Task".into(),
        title: Some("Roundtrip".into()),
        description: Some("line one\nline two".into()),
        tags: vec![
            "0x10".into(),
            "0o17".into(),
            "+5".into(),
            ".inf".into(),
            ".nan".into(),
        ],
        concept_id: "_tasks/rt-1".into(),
        body: "Body text.\n".into(),
        extensions: vec![
            ("okf_version".into(), ys("0.3")),
            ("affects_modules".into(), Yaml::Array(Vec::new())),
            ("facts".into(), Yaml::Hash(facts)),
        ],
        ..Default::default()
    };
    let md = original.to_markdown();
    assert!(md.contains("okf_version: '0.3'"), "md:\n{md}");
    let parsed = Concept::from_text(&md, original.concept_id.clone());
    assert_eq!(
        parsed.type_, "Task",
        "frontmatter must stay parsable:\n{md}"
    );
    assert_eq!(parsed.description.as_deref(), Some("line one\nline two"));
    assert_eq!(parsed.tags, original.tags);
    assert_eq!(parsed.ext_str("okf_version"), Some("0.3"));
    assert_eq!(
        parsed.ext("affects_modules"),
        Some(&Yaml::Array(Vec::new()))
    );
    let Some(Yaml::Hash(parsed_facts)) = parsed.ext("facts") else {
        panic!("facts hash lost:\n{md}");
    };
    assert_eq!(
        parsed_facts.get(&ys("previous_draft")),
        Some(&ys("# Heading\n\n  indented line\nsecond line\n"))
    );
    assert_eq!(
        parsed_facts.get(&ys("empty_list")),
        Some(&Yaml::Array(Vec::new()))
    );
    // Re-serializing preserves okf_version 0.3 as well.
    assert!(parsed.to_markdown().contains("okf_version: '0.3'"));
}

#[test]
fn frontmatter_roundtrip_keeps_trailing_blank_lines_of_a_final_keep_block_scalar() {
    for text in ["a\n\n", "a\n\n\n", "\n", "\n\n"] {
        let original = Concept {
            type_: "Knowledge-Spec".into(),
            title: Some("Trailing blank lines".into()),
            concept_id: "knowledge/spec/trailing".into(),
            body: "Body text.\n".into(),
            extensions: vec![("trailing".into(), ys(text))],
            ..Default::default()
        };
        let md = original.to_markdown();
        assert!(md.contains("trailing: |+\n"), "md:\n{md}");
        let parsed = Concept::from_text(&md, original.concept_id.clone());
        assert_eq!(
            parsed.type_, "Knowledge-Spec",
            "frontmatter must stay parsable:\n{md}"
        );
        assert_eq!(parsed.ext("trailing"), Some(&ys(text)), "md:\n{md}");
        assert_eq!(parsed.body, original.body, "md:\n{md}");
    }
}

#[test]
fn doc_islands_pairs_consecutive_disconnected_components() {
    let conn = Connection::open_in_memory().expect("mem db");
    conn.execute_batch(
        "CREATE TABLE knowledge_edges (doc_id TEXT, related_id TEXT, relation TEXT, \
                 kind TEXT, provenance TEXT, created_at REAL);",
    )
    .expect("schema");
    let id = |name: &str| format!("knowledge/spec/{name}");
    type IslandCase<'a> = (
        &'a str,
        &'a [&'a str],
        &'a [(&'a str, &'a str)],
        Vec<Vec<String>>,
    );
    // (tag, docs, edges inside a cluster, expected units)
    let cases: Vec<IslandCase<'_>> = vec![
        (
            "two-singletons",
            &["a", "b"],
            &[],
            vec![vec![id("a"), id("b")]],
        ),
        (
            "three-singletons",
            &["a", "b", "c"],
            &[],
            vec![vec![id("a"), id("b")], vec![id("a"), id("c")]],
        ),
        (
            "pair-and-singleton",
            &["a", "b", "c"],
            &[("a", "b")],
            vec![vec![id("a"), id("c")]],
        ),
        (
            "two-clusters",
            &["a1", "a2", "a3", "b1", "b2", "b3"],
            &[("a1", "a2"), ("a2", "a3"), ("b1", "b2"), ("b2", "b3")],
            vec![vec![id("a1"), id("b1")]],
        ),
        (
            "one-component",
            &["a", "b", "c"],
            &[("a", "b"), ("b", "c")],
            vec![],
        ),
    ];
    for (tag, docs, edges, expected) in cases {
        let (_bundle_dir, bundle) = scratch_bundle(&format!("islands-{tag}"));
        for name in docs {
            add_test_doc(&bundle, name, "body", "spec");
        }
        let shared_tag = (docs[0], docs[docs.len() - 1], "derived");
        let linked = edges.iter().map(|(from, to)| (*from, *to, "extracted"));
        for (from, to, kind) in linked.chain([shared_tag]) {
            conn.execute(
                "INSERT INTO knowledge_edges VALUES (?1, ?2, 'relates-to', ?3, 't', 1.0)",
                rusqlite::params![id(from), id(to), kind],
            )
            .expect("edge");
        }
        let islands = doc_islands(&conn, &bundle);
        assert_eq!(islands, expected, "{tag}");
        assert_eq!(doc_islands(&conn, &bundle), islands, "{tag}: deterministic");
        conn.execute_batch("DELETE FROM knowledge_edges")
            .expect("clear edges");
        std::fs::remove_dir_all(&bundle.root).ok();
    }
}

#[test]
fn supersede_chain_lists_knowledge_documents_only() {
    let (_bundle_dir, bundle) = scratch_bundle("chain-knowledge-only");
    let old = add_test_doc(&bundle, "Rules One", "body", "spec");
    let new = add_test_doc(&bundle, "Rules Two", "body", "spec");
    let memory = "memory/tribal/rules-note";
    write_memory(&bundle, memory, "note", "note\n", &[]);
    let conn = Connection::open_in_memory().expect("mem db");
    conn.execute_batch(
        "CREATE TABLE knowledge_edges (doc_id TEXT, related_id TEXT, relation TEXT, \
                 kind TEXT, provenance TEXT, created_at REAL);",
    )
    .expect("schema");
    for (newer, older) in [(new.as_str(), old.as_str()), (memory, new.as_str())] {
        conn.execute(
            "INSERT INTO knowledge_edges VALUES (?1, ?2, 'supersedes', 'extracted', 'declared', 1.0)",
            [newer, older],
        )
        .expect("edge");
    }

    let chain = supersede_chain(&conn, &bundle, &old)
        .expect("chain")
        .expect("document");
    let ids: Vec<&str> = chain.iter().map(|m| m.concept_id.as_str()).collect();
    assert_eq!(ids, [old.as_str(), new.as_str()]);
}

#[test]
fn flow_template_body_bounds_call_sequence_and_uses_structural_wording() {
    let chain_lines: Vec<String> = (0..45)
        .map(|i| format!("- `step_{i}` (function, app.rs:ra)"))
        .collect();
    let facts = FlowFacts {
        entry: "entry_fn".into(),
        total_steps: 45,
        truncated: true,
        chain_lines,
        leaves: vec!["leaf_fn".into()],
        modules: vec!["ra/app".into()],
        ..Default::default()
    };
    let body = flow_template_body(&facts);
    assert!(body.contains("(+25 more steps omitted)"), "{body}");
    assert!(
        !body.contains("`step_25`"),
        "excess steps must be capped:\n{body}"
    );
    assert!(
        body.contains("node or per-node callee limit"),
        "truncation note should cover per-node callee limit:\n{body}"
    );
    assert!(
        !body.contains("(side effects)"),
        "terminal wording should reflect structural edges, not side effects:\n{body}"
    );
}

/// The workflow's resource is the collision-safe coverage key when the
/// trace resolved one, not the bare entry name.
#[test]
fn generate_flow_workflow_keys_by_the_coverage_key() {
    let conn = Connection::open_in_memory().expect("mem db");
    conn.execute_batch(
        "CREATE TABLE repos (id TEXT, path TEXT);
             CREATE TABLE files (id INTEGER PRIMARY KEY, repo_id TEXT, path TEXT);
             CREATE TABLE symbols (id TEXT PRIMARY KEY, file_id INTEGER, name TEXT, \
              kind TEXT, qualified_name TEXT, line_start INTEGER, line_end INTEGER);
             CREATE TABLE edges (id INTEGER PRIMARY KEY, source_id TEXT, target_id TEXT, \
              target_name TEXT, kind TEXT, line INTEGER, resolution TEXT);
             INSERT INTO repos VALUES ('ra', '.');
             INSERT INTO files VALUES (1, 'ra', 'src/a.rs'), (2, 'ra', 'src/b.rs');
             INSERT INTO symbols VALUES
                 ('entry-a', 1, 'entry', 'function', 'a.entry', 1, 10),
                 ('entry-b', 2, 'entry', 'function', 'b.entry', 1, 10),
                 ('x', 1, 'x', 'function', 'a.x', 12, 15);
             INSERT INTO edges VALUES
                 (1, 'entry-a', 'x', 'x', 'calls', 2, 'exact');",
    )
    .expect("seed");
    let facts = gather_flow_facts(&conn, "entry", Some("entry-a")).expect("facts");
    assert_eq!(facts.coverage_key, "entry#a.rs");
    let (_bundle_dir, bundle) = scratch_bundle("flow-workflow-key");
    let cid = generate_flow_workflow(&bundle, "entry", &facts, 5).expect("workflow");
    let concept = bundle.read_concept(&cid).expect("concept");
    assert_eq!(concept.resource.as_deref(), Some("entry#a.rs"));
}

#[test]
fn flow_to_workflow_keys_annotations_by_node_id() {
    let conn = Connection::open_in_memory().expect("mem db");
    conn.execute_batch(
        "CREATE TABLE repos (id TEXT, path TEXT);
             CREATE TABLE files (id INTEGER PRIMARY KEY, repo_id TEXT, path TEXT);
             CREATE TABLE symbols (id TEXT PRIMARY KEY, file_id INTEGER, name TEXT, \
              kind TEXT, qualified_name TEXT, line_start INTEGER, line_end INTEGER);
             CREATE TABLE edges (id INTEGER PRIMARY KEY, source_id TEXT, target_id TEXT, \
              target_name TEXT, kind TEXT, line INTEGER, resolution TEXT);
             INSERT INTO repos VALUES ('ra', '.');
             INSERT INTO files VALUES (1, 'ra', 'src/a.rs'), (2, 'ra', 'src/b.rs');
             INSERT INTO symbols VALUES
                 ('entry', 1, 'entry', 'function', 'a.entry', 1, 10),
                 ('get_leaf', 1, 'get', 'function', 'a.get', 12, 15),
                 ('get_branch', 2, 'get', 'function', 'b.get', 1, 10),
                 ('x', 2, 'x', 'function', 'b.x', 12, 15),
                 ('y', 2, 'y', 'function', 'b.y', 16, 20);
             INSERT INTO edges VALUES
                 (1, 'entry', 'get_leaf', 'get', 'calls', 2, 'exact'),
                 (2, 'entry', 'get_branch', 'get', 'calls', 3, 'exact'),
                 (3, 'get_branch', 'x', 'x', 'calls', 4, 'exact'),
                 (4, 'get_branch', 'y', 'y', 'calls', 5, 'exact');",
    )
    .expect("seed");
    let facts = gather_flow_facts(&conn, "entry", Some("entry")).expect("facts");
    assert!(
        flow_to_workflow(&facts, 0).is_empty(),
        "max_steps=0 must not emit a truncation pseudo-step"
    );
    let steps = flow_to_workflow(&facts, 20);
    let leaf_step = steps
        .iter()
        .find(|s| s.symbol.as_deref() == Some("get") && s.file.as_deref() == Some("src/a.rs"))
        .expect("leaf get step");
    let branch_step = steps
        .iter()
        .find(|s| s.symbol.as_deref() == Some("get") && s.file.as_deref() == Some("src/b.rs"))
        .expect("branch get step");
    let leaf_desc = leaf_step.description.as_deref().unwrap_or("");
    let branch_desc = branch_step.description.as_deref().unwrap_or("");
    assert!(leaf_desc.contains("terminal"), "leaf: {leaf_desc}");
    assert!(
        !leaf_desc.contains("branches to"),
        "leaf conflated: {leaf_desc}"
    );
    assert!(branch_desc.contains("branches to"), "branch: {branch_desc}");
    assert!(
        !branch_desc.contains("terminal"),
        "branch conflated: {branch_desc}"
    );
}

#[test]
fn workflow_staleness_checks_file_only_steps_and_symbol_file_pairs() {
    let conn = compass_conn();
    conn.execute_batch(
        "INSERT INTO repos VALUES ('ra', '.');
             INSERT INTO files VALUES (1, 'ra', 'src/a.rs'), (2, 'ra', 'src/b.rs');
             INSERT INTO symbols VALUES ('s1', 2, 'moved_fn', 'function', 'b.moved_fn', 1);",
    )
    .expect("seed");
    let (_bundle_dir, bundle) = scratch_bundle("wf-stale");
    let cid = add_workflow(
        &bundle,
        "Deploy Check",
        vec![
            WorkflowStep {
                name: Some("Config".into()),
                description: Some("File only".into()),
                symbol: None,
                file: Some("config/missing.yaml".into()),
            },
            WorkflowStep {
                name: Some("Moved".into()),
                description: Some("Symbol moved to b.rs".into()),
                symbol: Some("moved_fn".into()),
                file: Some("src/a.rs".into()),
            },
            WorkflowStep {
                name: Some("Fresh".into()),
                description: Some("Symbol in b.rs".into()),
                symbol: Some("moved_fn".into()),
                file: Some("src/b.rs".into()),
            },
        ],
        Vec::new(),
        Vec::new(),
        Vec::new(),
        None,
    )
    .expect("add workflow");
    let report = check_workflow_staleness(&conn, &bundle, &cid)
        .expect("check")
        .expect("report");
    assert_eq!(
        report.stale_count(),
        2,
        "stale steps: {:?}",
        report
            .stale_details
            .iter()
            .map(|d| (&d.step, d.symbol_ok, d.file_ok))
            .collect::<Vec<_>>()
    );
    let cfg = report
        .stale_details
        .iter()
        .find(|d| d.step == "Config")
        .expect("file-only step reported stale");
    assert!(cfg.symbol_ok && !cfg.file_ok);
    let moved = report
        .stale_details
        .iter()
        .find(|d| d.step == "Moved")
        .expect("moved symbol in old file reported stale");
    assert!(!moved.symbol_ok && moved.file_ok);
}

#[test]
fn symbol_in_file_exact_lookup_is_index_driven() {
    let conn = cairn_store::schema::open_initialized(Path::new(":memory:")).expect("store");
    conn.execute_batch(
        "INSERT INTO repos (id, name, path) VALUES ('r1', 'r1', '.');
             INSERT INTO files (id, repo_id, path, language) VALUES
                 ('f1', 'r1', 'pkg/src/a.rs', 'rust'),
                 ('f2', 'r1', 'pkg/src/b.rs', 'rust');
             INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start) VALUES
                 ('s1', 'f1', 'parse', 'app.mod.Parser.parse', 'method', 1);",
    )
    .expect("seed");
    let plan = |pred: &str, params: &[&dyn rusqlite::ToSql]| -> Vec<String> {
        let mut stmt = conn
            .prepare(&format!(
                "EXPLAIN QUERY PLAN {SYMBOL_IN_FILE_SELECT}{pred} LIMIT 1"
            ))
            .expect("explain");
        let rows = stmt
            .query_map(params, |r| r.get::<_, String>(3))
            .expect("plan");
        rows.map(|row| row.expect("step")).collect()
    };
    let bare = rusqlite::params!["parse", "parse", "pkg/src/a.rs"];
    let repo = rusqlite::params!["parse", "parse", "r1", "pkg/src/a.rs"];
    for (shape, steps) in [
        (
            "bare",
            plan(&format!("{SYMBOL_IN_FILE_EXACT} AND f.path = ?3"), bare),
        ),
        (
            "repo",
            plan(
                &format!("{SYMBOL_IN_FILE_EXACT} AND f.repo_id = ?3 AND f.path = ?4"),
                repo,
            ),
        ),
    ] {
        assert!(
            steps.iter().all(|step| !step.starts_with("SCAN")),
            "{shape}: exact lookup must not scan: {steps:?}"
        );
    }
    // Combining LIKE into the symbol predicate forces a table scan.
    let combined = plan(
        "(s.name = ?1 OR s.qualified_name = ?1 OR s.qualified_name LIKE ?2 ESCAPE '\\' OR s.name = ?3) AND f.path = ?4",
        rusqlite::params!["parse", "%.parse", "parse", "pkg/src/a.rs"],
    );
    assert!(
        combined.iter().any(|step| step.starts_with("SCAN")),
        "combined LIKE plan must scan: {combined:?}"
    );
    // Functional coverage across exact, suffix, and repo-qualified paths.
    assert!(symbol_exists_in_file(&conn, "parse", "pkg/src/a.rs").expect("exact"));
    assert!(symbol_exists_in_file(&conn, "parse()", "r1/pkg/src/a.rs").expect("repo exact"));
    assert!(symbol_exists_in_file(&conn, "Parser.parse", "src/a.rs").expect("suffix"));
    assert!(symbol_exists_in_file(&conn, "mod.Parser.parse", "r1/src/a.rs").expect("repo suf"));
    assert!(!symbol_exists_in_file(&conn, "parse", "pkg/src/b.rs").expect("wrong file"));
    assert!(!symbol_exists_in_file(&conn, "missing", "pkg/src/a.rs").expect("missing sym"));
}

#[test]
fn sync_workflow_rejects_ambiguous_or_substring_entry() {
    let conn = Connection::open_in_memory().expect("mem db");
    conn.execute_batch(
        "CREATE TABLE repos (id TEXT, path TEXT);
             CREATE TABLE files (id INTEGER PRIMARY KEY, repo_id TEXT, path TEXT);
             CREATE TABLE symbols (id TEXT PRIMARY KEY, file_id INTEGER, name TEXT, \
              kind TEXT, qualified_name TEXT, line_start INTEGER, line_end INTEGER);
             CREATE TABLE edges (id INTEGER PRIMARY KEY, source_id TEXT, target_id TEXT, \
              target_name TEXT, kind TEXT, line INTEGER, resolution TEXT);
             INSERT INTO repos VALUES ('ra', '.');
             INSERT INTO files VALUES (1, 'ra', 'src/a.rs'), (2, 'ra', 'src/b.rs');
             INSERT INTO symbols VALUES
                 ('r1', 1, 'run', 'function', 'a.run', 1, 10),
                 ('r2', 2, 'run', 'function', 'b.run', 1, 10),
                 ('rp', 1, 'run_parser', 'function', 'a.run_parser', 12, 20),
                 ('h1', 1, 'helper', 'function', 'a.helper', 22, 30);
             INSERT INTO edges VALUES
                 (1, 'r1', 'h1', 'helper', 'calls', 2, 'exact'),
                 (2, 'r2', 'h1', 'helper', 'calls', 2, 'exact'),
                 (3, 'rp', 'h1', 'helper', 'calls', 14, 'exact');",
    )
    .expect("seed");
    let (_bundle_dir, bundle) = scratch_bundle("wf-sync-strict");
    let ambig_cid = add_workflow(
        &bundle,
        "Ambiguous Flow",
        vec![WorkflowStep {
            name: Some("Old".into()),
            description: Some("keep".into()),
            symbol: Some("run".into()),
            file: Some("src/a.rs".into()),
        }],
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Some("run"),
    )
    .expect("ambig wf");
    let ambig_res = sync_workflow(&conn, &bundle, &ambig_cid, 10)
        .expect("sync")
        .expect("result");
    assert!(
        ambig_res
            .error
            .as_deref()
            .is_some_and(|e| e.contains("ambiguous")),
        "ambiguous entry must be refused: {:?}",
        ambig_res.error
    );

    let sub_cid = add_workflow(
        &bundle,
        "Substring Flow",
        vec![WorkflowStep {
            name: Some("Old".into()),
            description: Some("keep".into()),
            symbol: Some("run_par".into()),
            file: Some("src/a.rs".into()),
        }],
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Some("run_par"),
    )
    .expect("sub wf");
    let sub_res = sync_workflow(&conn, &bundle, &sub_cid, 10)
        .expect("sync")
        .expect("result");
    assert!(
        sub_res.error.is_some(),
        "substring resource must not match run_parser"
    );

    let raw_facts = gather_flow_facts(&conn, "run", None).expect("ambig facts");
    assert_eq!(
        raw_facts.ambiguous_entry.len(),
        2,
        "FlowFacts must surface ambiguous_entry"
    );

    // Preview mode computes the step delta without mutating the file on disk.
    let ok_cid = add_workflow(
        &bundle,
        "Exact Flow",
        vec![WorkflowStep {
            name: Some("Manual".into()),
            description: Some("keep".into()),
            symbol: Some("run_parser".into()),
            file: Some("src/a.rs".into()),
        }],
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Some("run_parser"),
    )
    .expect("exact wf");
    let wf_path = bundle.root.join(format!("{ok_cid}.md"));
    let before = std::fs::read_to_string(&wf_path).expect("before");
    let preview = sync_workflow_opts(&conn, &bundle, &ok_cid, 10, false)
        .expect("preview")
        .expect("result");
    assert!(preview.error.is_none(), "{:?}", preview.error);
    assert_eq!(preview.old_step_count, 1);
    assert_eq!(preview.new_step_count, 2);
    assert_eq!(preview.removed, vec!["Manual".to_string()]);
    assert_eq!(
        std::fs::read_to_string(&wf_path).expect("after preview"),
        before,
        "preview must not write to disk"
    );

    // A link accepted while the sync waits for the folder lock stays.
    let held = bundle.lock().expect("lock");
    let (root, id) = (bundle.root.clone(), ok_cid.clone());
    let sync = std::thread::spawn(move || {
        sync_workflow(&conn, &Bundle::new(root), &id, 10).map(|result| result.is_some())
    });
    std::thread::sleep(std::time::Duration::from_millis(500));
    let mut current = bundle.read_concept(&ok_cid).expect("workflow");
    crate::tools_km::accept_link(&mut current, "knowledge/spec/a", "relates-to", "same rule");
    bundle.write_concept(&mut current).expect("accept");
    drop(held);
    assert!(sync.join().expect("thread").expect("sync"));
    let synced = std::fs::read_to_string(&wf_path).expect("synced");
    assert!(synced.contains("knowledge/spec/a"), "{synced}");
    assert!(!synced.contains("Manual"), "{synced}");
}

#[test]
fn semantic_knowledge_search_honors_custom_threshold() {
    let (_bundle_dir, bundle) = scratch_bundle("kn-thresh");
    let _pin = EmbedEnvPin::new(Some("hash"), &bundle.root);
    let cid = add_test_doc(&bundle, "Refund policy", "How does the refund work", "spec");
    let conn = Connection::open_in_memory().expect("mem db");
    conn.execute_batch(
        "CREATE TABLE knowledge_embeddings (doc_id TEXT NOT NULL, chunk_index INTEGER NOT NULL,
                 model TEXT NOT NULL, dim INTEGER NOT NULL, vec BLOB NOT NULL, chunk TEXT NOT NULL,
                 embedded_at TEXT, PRIMARY KEY (doc_id, chunk_index, model));",
    )
    .expect("schema");
    let env = semantic_env();
    let chunk = "Refund policy How does the refund work";
    let floats: Vec<f32> = crate::tools_search::hash_vec(chunk)
        .iter()
        .map(|v| *v as f32)
        .collect();
    conn.execute(
        "INSERT INTO knowledge_embeddings VALUES (?1, 0, ?2, ?3, ?4, ?5, NULL)",
        rusqlite::params![
            cid,
            env.model,
            floats.len() as i64,
            crate::tools_search::floats_to_blob(&floats),
            chunk
        ],
    )
    .expect("embedding row");

    let query = "how does it work";
    let low = search_knowledge_docs_with_threshold(&conn, &bundle, query, 10, 0.1)
        .expect("low threshold");
    assert_eq!(low.len(), 1);
    let high = search_knowledge_docs_with_threshold(&conn, &bundle, query, 10, 0.99)
        .expect("high threshold");
    assert!(
        high.is_empty(),
        "threshold 0.99 must filter out lower-similarity hit: {high:?}"
    );
}

#[test]
fn unique_ref_id_varies_and_reflect_skips_unparsable_frontmatter() {
    let id1 = unique_ref_id();
    let id2 = unique_ref_id();
    assert_ne!(id1, id2);
    assert!(
        !id1.ends_with("0006") || !id2.ends_with("0006"),
        "ref id must carry unique suffix, not suffix length: {id1}, {id2}"
    );

    let (_bundle_dir, bundle) = scratch_bundle("broken-fm");
    let conn = memory_conn();
    conn.execute("INSERT INTO symbols VALUES ('ok_sym', 'mod.ok_sym')", [])
        .expect("sym");
    let broken_path = bundle.root.join("memory/drafts/broken.md");
    std::fs::create_dir_all(broken_path.parent().expect("parent")).expect("dir");
    let raw = "---\ntitle: [unterminated\n---\n\nSee `ok_sym`.\n";
    std::fs::write(&broken_path, raw).expect("write");

    let summary = reflect_store(&bundle, &conn).expect("reflect");
    assert_eq!(summary.changed, 0);
    assert_eq!(
        std::fs::read_to_string(&broken_path).expect("read"),
        raw,
        "reflect_store must not rewrite unparsable frontmatter"
    );

    let bc = batch_critic(&conn, &bundle).expect("batch critic");
    assert_eq!(bc.tribal, 0);
    assert_eq!(bc.dropped, 0);
    assert_eq!(
        std::fs::read_to_string(&broken_path).expect("read"),
        raw,
        "batch_critic must not rewrite unparsable frontmatter"
    );

    record_references_batch(
        &conn,
        &[
            ("memory/tribal/a".into(), "ctx a".into()),
            ("memory/tribal/b".into(), "ctx b".into()),
        ],
        "sess-1",
    );
    let ref_count: i64 = scalar(
        &conn,
        "SELECT COUNT(DISTINCT id) FROM memory_refs WHERE session_id = 'sess-1'",
        rusqlite::params![],
    );
    assert_eq!(ref_count, 2);
}
