use std::collections::HashSet;
use std::path::PathBuf;

use rusqlite::Connection;
use serde_json::Value;
use yaml_rust2::Yaml;

use crate::tools_km::{self, Bundle};

use super::adapters::{CONVERTED_ORIGIN, fed_binary_docs};
use super::classify::{classify_doc, fnmatch_name};
use super::config::{
    IngestConfig, ingest_config_with_warnings, json_error_text, utf8_decode_error_text,
};
use super::executor::{execute_manifest, predict_dangling};
use super::identity::{SLUG_MAX, build_identity, sha1_hex8, stable_id};
use super::parse::{ParsedDoc, parse_source_doc, ys, ystr};
use super::staging::{ManifestRow, StagedRow, run_ingest};

fn scratch(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("cairn-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

fn convert_fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/convert")
        .join(name)
}

#[test]
fn docx_converts_natively() {
    let docx = convert_fixture("sample.docx");
    let golden = std::fs::read_to_string(convert_fixture("sample.docx.md")).expect("golden");
    let (docs, skipped) =
        fed_binary_docs(std::slice::from_ref(&docx), None, &mut HashSet::new()).expect("adapter");
    assert!(skipped.is_empty(), "{skipped:?}");
    assert_eq!(docs.len(), 1);
    assert_eq!(docs[0].2, golden.trim_end());
    assert_eq!(docs[0].3, CONVERTED_ORIGIN);
}

#[test]
fn pdf_extracts_text_natively() {
    let pdf = convert_fixture("gateway.pdf");
    let (docs, skipped) =
        fed_binary_docs(std::slice::from_ref(&pdf), None, &mut HashSet::new()).expect("adapter");
    assert!(skipped.is_empty(), "{skipped:?}");
    assert_eq!(docs.len(), 1);
    assert!(docs[0].2.contains("Deploy the gateway"));
    assert!(docs[0].2.contains("Route traffic through the edge proxy."));
}

#[test]
fn corrupt_binary_docs_skip_with_the_conversion_failed_reason() {
    let dir = scratch("ingest-corrupt");
    let docx = dir.join("spec.docx");
    std::fs::write(&docx, b"PK").expect("docx");
    let pdf = dir.join("spec.pdf");
    std::fs::write(&pdf, b"%PDF-1.4 not a real document").expect("pdf");
    let blank = convert_fixture("blank.pdf");

    let (docs, skipped) =
        fed_binary_docs(&[docx, pdf, blank], None, &mut HashSet::new()).expect("adapter");
    assert!(docs.is_empty());
    let reasons: Vec<&str> = skipped.iter().map(|(_, r)| r.as_str()).collect();
    assert_eq!(reasons.len(), 3, "{reasons:?}");
    assert!(reasons[0].starts_with("conversion failed:"), "{reasons:?}");
    assert!(reasons[1].starts_with("conversion failed:"), "{reasons:?}");
    assert_eq!(reasons[2], "empty extraction");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sha1_hex8_matches_the_reference_vector() {
    // echo -n "abc" | shasum
    assert_eq!(sha1_hex8(b"abc"), "a9993e36");
    assert_eq!(
        sha1_hex8(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
        "84983e44"
    );
}

#[test]
fn fnmatch_covers_the_skip_list_shapes() {
    assert!(fnmatch_name("changelog.md", "changelog*"));
    assert!(fnmatch_name("meeting-notes-2.md", "meeting-notes*"));
    assert!(fnmatch_name("release-template.md", "*-template.md"));
    assert!(!fnmatch_name("intro.md", "template*"));
    assert!(fnmatch_name("notes", "note?"));
    assert!(!fnmatch_name("notex", "note[!x]s"));
}

#[test]
fn parse_reads_frontmatter_status_and_heading_title() {
    let doc = parse_source_doc(
        "---\ntitle: Fed title\ntags: [a, b]\nstatus: proposed\nextra: keep\n---\n\n# Body\n\nText.\n",
    );
    assert_eq!(doc.title.as_deref(), Some("Fed title"));
    assert_eq!(doc.status.as_deref(), Some("proposed"));
    assert_eq!(doc.tags, vec!["a", "b"]);
    assert!(doc.extensions.contains_key(&ys("extra")));

    let doc = parse_source_doc("# Just a heading\n\n**Status:** accepted\n");
    assert_eq!(doc.title.as_deref(), Some("Just a heading"));
    assert_eq!(doc.status.as_deref(), Some("accepted"));

    // malformed YAML falls back to minimal pairs; unclosed brackets drop
    let doc = parse_source_doc("---\nbroken: [unclosed\nplain: hello\n---\nbody\n");
    assert_eq!(doc.body, "body");
    assert!(!doc.extensions.contains_key(&ys("broken")));
    assert_eq!(
        doc.extensions.get(&ys("plain")).and_then(|v| ystr(Some(v))),
        Some("hello".to_string())
    );
}

#[test]
fn classify_routes_titles_paths_and_draft_status() {
    let rules = IngestConfig::default();
    let spec = ParsedDoc {
        title: Some("Auth token design".into()),
        status: Some("accepted".into()),
        ..Default::default()
    };
    assert_eq!(
        classify_doc(&spec, "001.md", false, &rules).doc_type,
        "spec"
    );

    let adr = ParsedDoc {
        title: Some("Rotate keys".into()),
        status: None,
        ..Default::default()
    };
    assert_eq!(
        classify_doc(&adr, "docs/adr/0012-rotate-keys.md", false, &rules).doc_type,
        "decision"
    );

    let draft = ParsedDoc {
        title: Some("Design draft".into()),
        status: Some("draft".into()),
        ..Default::default()
    };
    let classified = classify_doc(&draft, "note.md", false, &rules);
    assert_eq!(classified.skip_reason.as_deref(), Some("status: draft"));
    let readmitted = classify_doc(&draft, "note.md", true, &rules);
    assert!(readmitted.extra_tags.contains(&"draft".to_string()));
}

#[test]
fn build_identity_carries_stable_id_tags_and_modules() {
    let parsed = ParsedDoc {
        title: Some("Auth token design".into()),
        status: Some("accepted".into()),
        ..Default::default()
    };
    let identity = build_identity("workspace", "001-auth-design.md", &parsed, None);
    assert_eq!(identity.stable_id, "workspace-001-auth-design-md");
    assert_eq!(
        identity.title,
        "workspace-001-auth-design-md — Auth token design"
    );
    assert_eq!(
        identity.slug,
        "workspace-001-auth-design-md-auth-token-design"
    );
    assert_eq!(
        identity.tags,
        vec!["workspace-001-auth-design-md", "workspace"]
    );
    assert!(identity.affects_modules.is_empty());

    let nested = build_identity("repo", "docs/sub/page.md", &parsed, None);
    assert_eq!(nested.affects_modules, vec!["docs/sub"]);
}

#[test]
fn long_paths_digest_anchor_the_stable_id() {
    let long_rel = format!("{}.md", "x".repeat(80));
    let id = stable_id("workspace", &long_rel);
    assert!(id.chars().count() <= SLUG_MAX);
    assert!(id.contains('-'));
    assert_eq!(id.split('-').next_back().unwrap().len(), 8);
}

#[test]
fn ingest_config_warnings_match_shapes() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("cairn-cfg-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");

    // missing file: no warnings, defaults
    let (config, warnings) = ingest_config_with_warnings(&dir);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(config.classification.is_empty());

    // invalid JSON
    std::fs::write(dir.join("cairn.json"), "{not json").expect("write");
    let (_, warnings) = ingest_config_with_warnings(&dir);
    let shown = dir.join("cairn.json").display().to_string();
    assert_eq!(
        warnings,
        vec![format!(
            "warning: {shown}: invalid JSON (Expecting property name enclosed \
             in double quotes: line 1 column 2 (char 1)); ignoring config"
        )],
        "{warnings:?}"
    );

    // top-level must be an object
    std::fs::write(dir.join("cairn.json"), "[1, 2]").expect("write");
    let (_, warnings) = ingest_config_with_warnings(&dir);
    assert_eq!(
        warnings,
        vec![format!(
            "warning: {}: top-level JSON must be an object; ignoring config",
            dir.join("cairn.json").display()
        )],
        "{warnings:?}"
    );

    // non-object ingest section
    std::fs::write(dir.join("cairn.json"), "{\"ingest\": []}").expect("write");
    let (_, warnings) = ingest_config_with_warnings(&dir);
    assert_eq!(
        warnings,
        vec![format!(
            "warning: {}: 'ingest' must be a JSON object; ignoring",
            dir.join("cairn.json").display()
        )],
        "{warnings:?}"
    );

    // invalid UTF-8: UnicodeDecodeError-style text
    std::fs::write(dir.join("cairn.json"), b"{\"a\": 1}\n\xe2\x80").expect("write");
    let (_, warnings) = ingest_config_with_warnings(&dir);
    assert_eq!(
        warnings,
        vec![format!(
            "warning: {}: not valid UTF-8 ('utf-8' codec can't decode bytes in position 9-10: unexpected end of data); ignoring config",
            dir.join("cairn.json").display()
        )],
        "{warnings:?}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn json_error_text_matches_the_reference_vectors() {
    let mapped = |raw: &str| -> String {
        let e = serde_json::from_str::<Value>(raw).expect_err("must fail");
        json_error_text(raw, &e)
    };
    assert_eq!(mapped(""), "Expecting value: line 1 column 1 (char 0)");
    assert_eq!(mapped("x"), "Expecting value: line 1 column 1 (char 0)");
    assert_eq!(
        mapped("{not json"),
        "Expecting property name enclosed in double quotes: line 1 column 2 (char 1)"
    );
    assert_eq!(
        mapped("{"),
        "Expecting property name enclosed in double quotes: line 1 column 2 (char 1)"
    );
    assert_eq!(mapped("{} {}"), "Extra data: line 1 column 4 (char 3)");
    assert_eq!(mapped("nul"), "Expecting value: line 1 column 1 (char 0)");
    assert_eq!(mapped("nul "), "Expecting value: line 1 column 1 (char 0)");
    assert_eq!(
        mapped("{\"a\":tru"),
        "Expecting value: line 1 column 6 (char 5)"
    );
    assert_eq!(
        mapped("{\"a\": "),
        "Expecting value: line 1 column 7 (char 6)"
    );
    // shapes without a verified mapping keep serde's own wording
    assert_eq!(
        mapped("\"abc"),
        "EOF while parsing a string at line 1 column 4"
    );
    assert_eq!(mapped("[1,]"), "trailing comma at line 1 column 4");
}

#[test]
fn utf8_decode_error_text_matches_the_reference_vectors() {
    let cases: &[(&[u8], &str)] = &[
        (
            b"a\x80",
            "'utf-8' codec can't decode byte 0x80 in position 1: invalid start byte",
        ),
        (
            b"\xe2(",
            "'utf-8' codec can't decode byte 0xe2 in position 0: invalid continuation byte",
        ),
        (
            b"\xe2\x80",
            "'utf-8' codec can't decode bytes in position 0-1: unexpected end of data",
        ),
        (
            b"\xf8",
            "'utf-8' codec can't decode byte 0xf8 in position 0: invalid start byte",
        ),
        (
            b"\xe2\x80(",
            "'utf-8' codec can't decode bytes in position 0-1: invalid continuation byte",
        ),
        (
            b"\xc3",
            "'utf-8' codec can't decode byte 0xc3 in position 0: unexpected end of data",
        ),
        (
            b"\xc0\x80",
            "'utf-8' codec can't decode byte 0xc0 in position 0: invalid start byte",
        ),
        (
            b"\xed\xa0\x80",
            "'utf-8' codec can't decode byte 0xed in position 0: invalid continuation byte",
        ),
        (
            b"\xf4\x90\x80\x80",
            "'utf-8' codec can't decode byte 0xf4 in position 0: invalid continuation byte",
        ),
        (
            b"\xe0\x80\x80",
            "'utf-8' codec can't decode byte 0xe0 in position 0: invalid continuation byte",
        ),
    ];
    for (raw, expected) in cases {
        assert_eq!(
            utf8_decode_error_text(raw).as_deref(),
            Some(*expected),
            "input {raw:?}"
        );
    }
    assert_eq!(utf8_decode_error_text(b"valid \xe2\x82\xac text"), None);
}

#[test]
fn manifest_carries_isoformat_timestamp_and_first_seen_counts() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("cairn-manifest-{}-{nanos}", std::process::id()));
    let fed = dir.join("fed");
    std::fs::create_dir_all(&fed).expect("fed dir");
    // 001 classifies by title ("guide" -> workflow) before 002's numbered
    // filename (-> decision), so first-seen order is workflow, decision.
    std::fs::write(
        fed.join("001-setup-guide.md"),
        "# Setup guide\n\nHow to set up.\n\n**Status:** accepted\n",
    )
    .expect("001");
    std::fs::write(
        fed.join("002-rotate-keys.md"),
        "# Rotate keys\n\nSupersedes nothing.\n\n**Status:** accepted\n",
    )
    .expect("002");

    let workspace = dir.join("ws");
    std::fs::create_dir_all(&workspace).expect("ws");
    let manifest = run_ingest(
        &workspace,
        &[],
        std::slice::from_ref(&fed),
        &[],
        None,
        false,
    )
    .expect("ingest");
    assert_eq!(manifest.accepted, 2);

    let text = std::fs::read_to_string(workspace.join(".cairn/ingest-outbox/manifest.json"))
        .expect("manifest");
    let parsed: serde_json::Value = serde_json::from_str(&text).expect("json");
    let stamp = parsed["generated_at"].as_str().expect("generated_at");
    assert!(
        stamp.ends_with("+00:00") && stamp.contains('.'),
        "datetime.isoformat() shape expected, got {stamp}"
    );
    let by_type: Vec<&str> = parsed["counts"]["by_type"]
        .as_object()
        .expect("by_type")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        by_type,
        vec!["workflow", "decision"],
        "counts keep first-seen order, not sorted order"
    );
    std::fs::remove_dir_all(&dir).ok();
}

fn mem_db() -> Connection {
    let conn = Connection::open_in_memory().expect("mem db");
    cairn_store::schema::apply_schema(&conn).expect("schema");
    conn
}

#[test]
fn execute_manifest_preserves_collision_slugs() {
    let dir = scratch("ingest-collision");
    let docs = dir.join("docs");
    let ws = dir.join("ws");
    std::fs::create_dir_all(&docs).expect("docs");
    std::fs::create_dir_all(&ws).expect("ws");
    std::fs::write(docs.join("foo_bar.md"), "# Same Heading\n\nBody one.\n").expect("a");
    std::fs::write(docs.join("foo-bar.md"), "# Same Heading\n\nBody two.\n").expect("b");

    let manifest =
        run_ingest(&ws, &[], std::slice::from_ref(&docs), &[], None, false).expect("stage");
    assert_eq!(manifest.accepted, 2);

    let conn = mem_db();
    let bundle = Bundle::new(dir.join("knowledge"));
    let report = execute_manifest(&manifest, &conn, &bundle, &ws, None).expect("execute");
    assert!(report.count_ok, "expected count_ok: {report:?}");
    assert_eq!(report.store_count, 2);
    let unique: HashSet<&String> = report.written.iter().collect();
    assert_eq!(unique.len(), 2, "colliding docs must keep distinct ids");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn execute_manifest_uses_returned_disambiguated_id() {
    let dir = scratch("ingest-disambig");
    let docs = dir.join("docs");
    let ws = dir.join("ws");
    std::fs::create_dir_all(&docs).expect("docs");
    std::fs::create_dir_all(&ws).expect("ws");
    std::fs::write(
        docs.join("spec.md"),
        "# Incoming Spec Title\n\nIncoming body.\n",
    )
    .expect("spec");

    let manifest =
        run_ingest(&ws, &[], std::slice::from_ref(&docs), &[], None, false).expect("stage");
    let staged = match &manifest.rows[0] {
        ManifestRow::Staged(row) => row,
        ManifestRow::Skipped(_) => panic!("expected staged row"),
    };
    let staged_slug = staged.concept_id.rsplit('/').next().expect("slug");

    let conn = mem_db();
    let bundle = Bundle::new(dir.join("knowledge"));
    // Pre-occupy the exact base slug with a different title so storage disambiguates.
    let existing_id = tools_km::add_document_with_slug(
        &bundle,
        "Different Existing Title",
        "Existing body.",
        &staged.doc_type,
        vec![],
        vec![],
        vec![],
        None,
        None,
        None,
        None,
        None,
        "manual",
        Some(staged_slug),
        None,
        None,
    )
    .expect("seed existing");
    assert_eq!(existing_id, staged.concept_id);

    let report = execute_manifest(&manifest, &conn, &bundle, &ws, None).expect("execute");
    assert_eq!(report.written.len(), 1);
    assert_ne!(
        report.written[0], existing_id,
        "must keep disambiguated id returned by storage"
    );
    assert!(
        report.count_ok,
        "accounting must use returned id: {report:?}"
    );
    assert_eq!(report.store_count, 2);
    assert!(report.validate_ok, "validation must pass: {report:?}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn status_maps_to_doc_status_and_draft_gate_is_scoped() {
    let dir = scratch("ingest-status");
    let docs = dir.join("docs");
    let ws = dir.join("ws");
    std::fs::create_dir_all(&docs).expect("docs");
    std::fs::create_dir_all(&ws).expect("ws");
    std::fs::write(
        docs.join("01-superseded.md"),
        "---\ntitle: Old Decision\nstatus: superseded\n---\n\nReplaced.\n",
    )
    .expect("superseded");
    std::fs::write(
        docs.join("02-deprecated.md"),
        "---\ntitle: Legacy API\nstatus: deprecated\n---\n\nDeprecated.\n",
    )
    .expect("deprecated");
    std::fs::write(
        docs.join("03-archived.md"),
        "---\ntitle: Retired Spec\nstatus: archived\n---\n\nArchived.\n",
    )
    .expect("archived");
    std::fs::write(
        docs.join("04-draft.md"),
        "---\ntitle: Draft Spec\nstatus: draft\n---\n\nWork in progress.\n",
    )
    .expect("draft");

    let manifest = run_ingest(&ws, &[], std::slice::from_ref(&docs), &[], None, false)
        .expect("stage without drafts");
    assert_eq!(manifest.accepted, 3);
    assert_eq!(manifest.skipped, 1);

    let conn = mem_db();
    let bundle = Bundle::new(dir.join("knowledge"));
    let report = execute_manifest(&manifest, &conn, &bundle, &ws, None).expect("execute");
    assert!(report.count_ok, "{report:?}");
    let read_status = |needle: &str| -> (Option<String>, Vec<String>) {
        let cid = report
            .written
            .iter()
            .find(|id| id.contains(needle))
            .expect("written id");
        let c = bundle.read_concept(cid).expect("concept");
        (c.ext_str("doc_status").map(str::to_string), c.tags)
    };
    let (sup_status, sup_tags) = read_status("old-decision");
    assert_eq!(sup_status.as_deref(), Some("superseded"));
    assert!(!sup_tags.iter().any(|t| t == "draft"));
    let (dep_status, dep_tags) = read_status("legacy-api");
    assert_eq!(dep_status.as_deref(), Some("archived"));
    assert!(!dep_tags.iter().any(|t| t == "draft"));
    let (arc_status, arc_tags) = read_status("retired-spec");
    assert_eq!(arc_status.as_deref(), Some("archived"));
    assert!(!arc_tags.iter().any(|t| t == "draft"));

    let with_drafts = run_ingest(&ws, &[], std::slice::from_ref(&docs), &[], None, true)
        .expect("stage with drafts");
    assert_eq!(with_drafts.accepted, 4);
    assert_eq!(with_drafts.skipped, 0);
    let staged_draft = with_drafts
        .rows
        .iter()
        .filter_map(|r| match r {
            ManifestRow::Staged(s) if s.concept_id.contains("draft-spec") => Some(s),
            _ => None,
        })
        .next()
        .expect("staged draft");
    assert!(staged_draft.tags.iter().any(|t| t == "draft"));
    let staged_sup = with_drafts
        .rows
        .iter()
        .filter_map(|r| match r {
            ManifestRow::Staged(s) if s.concept_id.contains("old-decision") => Some(s),
            _ => None,
        })
        .next()
        .expect("staged superseded");
    assert!(!staged_sup.tags.iter().any(|t| t == "draft"));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn execute_manifest_rolls_back_on_mid_batch_failure() {
    let dir = scratch("ingest-rollback");
    let docs = dir.join("docs");
    let ws = dir.join("ws");
    std::fs::create_dir_all(&docs).expect("docs");
    std::fs::create_dir_all(&ws).expect("ws");
    std::fs::write(docs.join("a.md"), "# Alpha\n\nVersion two.\n").expect("a");
    std::fs::write(docs.join("b.md"), "# Beta\n\nBrand new.\n").expect("b");
    std::fs::write(docs.join("c.md"), "# Gamma\n\nWill fail.\n").expect("c");

    let manifest =
        run_ingest(&ws, &[], std::slice::from_ref(&docs), &[], None, false).expect("stage");
    assert_eq!(manifest.accepted, 3);
    let staged_rows: Vec<&StagedRow> = manifest
        .rows
        .iter()
        .filter_map(|r| match r {
            ManifestRow::Staged(s) => Some(s.as_ref()),
            ManifestRow::Skipped(_) => None,
        })
        .collect();
    let a_slug = staged_rows[0]
        .concept_id
        .rsplit('/')
        .next()
        .expect("a slug");
    let b_cid = staged_rows[1].concept_id.clone();
    let c_cid = staged_rows[2].concept_id.clone();

    let conn = mem_db();
    let bundle = Bundle::new(dir.join("knowledge"));
    // Seed Alpha v1 so rollback must restore its prior content.
    let a_id = tools_km::add_document_with_slug(
        &bundle,
        &staged_rows[0].title,
        "Version one.",
        &staged_rows[0].doc_type,
        vec![],
        vec![],
        vec![],
        None,
        None,
        None,
        None,
        None,
        "imported",
        Some(a_slug),
        None,
        None,
    )
    .expect("seed alpha v1");
    // Block the third target path with a directory: it cannot be read for backup.
    let blocker = bundle.root.join(format!("{c_cid}.md"));
    std::fs::create_dir_all(&blocker).expect("blocker dir");
    std::fs::write(blocker.join("keep.txt"), "untouched").expect("marker");

    let err = execute_manifest(&manifest, &conn, &bundle, &ws, None)
        .expect_err("mid-batch failure must return Err");
    // The read failure aborts the write phase: no rollback reaches the blocker.
    let read_err = std::fs::read(&blocker)
        .expect_err("a directory cannot be read")
        .to_string();
    assert!(err.0.contains(&read_err), "{err}");
    assert!(!err.0.contains("rollback incomplete"), "{err}");
    assert!(
        blocker.is_dir() && blocker.join("keep.txt").is_file(),
        "the unreadable path must be neither written nor removed"
    );

    let after_a = bundle.read_concept(&a_id).expect("alpha restored");
    assert!(
        after_a.body.contains("Version one."),
        "prior document must be restored on rollback, got: {}",
        after_a.body
    );
    assert!(
        !bundle.root.join(format!("{b_cid}.md")).exists(),
        "newly written document must be removed on rollback"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn execute_manifest_refuses_to_write_when_the_log_cannot_be_backed_up() {
    let dir = scratch("ingest-unreadable-log");
    let docs = dir.join("docs");
    let ws = dir.join("ws");
    std::fs::create_dir_all(&docs).expect("docs");
    std::fs::create_dir_all(&ws).expect("ws");
    std::fs::write(docs.join("spec.md"), "# Valid Spec\n\nGood body.\n").expect("spec");

    let manifest =
        run_ingest(&ws, &[], std::slice::from_ref(&docs), &[], None, false).expect("stage");
    let staged_cid = match &manifest.rows[0] {
        ManifestRow::Staged(row) => row.concept_id.clone(),
        ManifestRow::Skipped(_) => panic!("expected staged row"),
    };
    let conn = mem_db();
    let bundle = Bundle::new(dir.join("knowledge"));
    // A directory where log.md belongs cannot be read for backup.
    let log_blocker = bundle.root.join("log.md");
    std::fs::create_dir_all(&log_blocker).expect("log blocker");

    let read_err = std::fs::read(&log_blocker)
        .expect_err("a directory cannot be read")
        .to_string();
    let err = execute_manifest(&manifest, &conn, &bundle, &ws, None)
        .expect_err("an unreadable log must refuse the write phase");
    assert!(err.0.contains(&read_err), "{err}");
    assert!(
        !bundle.root.join(format!("{staged_cid}.md")).exists(),
        "no document may be written"
    );
    assert!(
        log_blocker.is_dir(),
        "the unreadable log must not be removed"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn validate_ok_ignores_unrelated_malformed_bundle_concepts() {
    let dir = scratch("ingest-validate-scope");
    let docs = dir.join("docs");
    let ws = dir.join("ws");
    std::fs::create_dir_all(&docs).expect("docs");
    std::fs::create_dir_all(&ws).expect("ws");
    std::fs::write(docs.join("spec.md"), "# Valid Spec\n\nGood body.\n").expect("spec");

    let manifest =
        run_ingest(&ws, &[], std::slice::from_ref(&docs), &[], None, false).expect("stage");
    let conn = mem_db();
    let bundle = Bundle::new(dir.join("knowledge"));
    std::fs::create_dir_all(bundle.root.join("notes")).expect("notes");
    std::fs::write(
        bundle.root.join("notes/handwritten.md"),
        "Plain note without OKF frontmatter.\n",
    )
    .expect("broken note");

    let report = execute_manifest(&manifest, &conn, &bundle, &ws, None).expect("execute");
    assert!(
        report.validate_ok,
        "unrelated malformed concept must not fail ingest validation: {report:?}"
    );
    assert_eq!(report.validate_errors, 0);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn repo_scan_resolves_dot_and_rejects_filesystem_root() {
    let dir = scratch("ingest-repo-dot");
    let repo = dir.join("my-service");
    let ws = dir.join("ws");
    std::fs::create_dir_all(repo.join("docs")).expect("repo docs");
    std::fs::create_dir_all(&ws).expect("ws");
    std::fs::write(
        repo.join("docs/spec.md"),
        "# Service Spec\n\nService details.\n",
    )
    .expect("spec");

    let dotdot_repo = repo.join("docs/..");
    assert!(dotdot_repo.file_name().is_none());
    let manifest = run_ingest(
        &ws,
        &[],
        &[],
        std::slice::from_ref(&dotdot_repo),
        None,
        false,
    )
    .expect("stage parent-relative repo");
    assert_eq!(manifest.accepted, 1);
    let staged = match &manifest.rows[0] {
        ManifestRow::Staged(s) => s,
        ManifestRow::Skipped(_) => panic!("expected staged"),
    };
    assert_eq!(staged.repo, "my-service");
    assert_eq!(staged.affects_repos, vec!["my-service"]);
    assert_eq!(staged.resource, "my-service/docs/spec.md");

    // Workspace-as-repo with default .cairn/ingest-outbox is allowed.
    let self_ws = run_ingest(&repo, &[], &[], std::slice::from_ref(&repo), None, false)
        .expect("repo root as workspace with default outbox");
    assert_eq!(self_ws.accepted, 1);

    let root_err = run_ingest(&ws, &[], &[], &[PathBuf::from("/")], None, false)
        .expect_err("filesystem root has no repo name");
    assert!(
        root_err.contains("no directory name"),
        "unexpected error: {root_err}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn absolute_fed_file_does_not_leak_host_path() {
    let dir = scratch("ingest-abs-file");
    let ext_a = dir.join("folder-one");
    let ext_b = dir.join("folder-two");
    let ws = dir.join("ws");
    std::fs::create_dir_all(&ext_a).expect("ext_a");
    std::fs::create_dir_all(&ext_b).expect("ext_b");
    std::fs::create_dir_all(ws.join("notes")).expect("ws notes");

    let file_a = ext_a.join("architecture.md");
    let file_b = ext_b.join("architecture.md");
    let content = "# Gateway Architecture\n\nEdge routing details.\n";
    std::fs::write(&file_a, content).expect("file_a");
    std::fs::write(&file_b, content).expect("file_b");

    let m_a =
        run_ingest(&ws, std::slice::from_ref(&file_a), &[], &[], None, false).expect("stage a");
    let m_b =
        run_ingest(&ws, std::slice::from_ref(&file_b), &[], &[], None, false).expect("stage b");
    let row_a = match &m_a.rows[0] {
        ManifestRow::Staged(s) => s,
        ManifestRow::Skipped(_) => panic!("expected staged a"),
    };
    let row_b = match &m_b.rows[0] {
        ManifestRow::Staged(s) => s,
        ManifestRow::Skipped(_) => panic!("expected staged b"),
    };
    assert_eq!(row_a.resource, "workspace/architecture.md");
    assert!(!row_a.title.contains("folder-one"));
    assert!(!row_a.body.contains("folder-one"));
    assert!(row_a.body.contains("Source: workspace/architecture.md"));
    assert_eq!(
        row_a.concept_id, row_b.concept_id,
        "moving an external file must preserve concept identity"
    );

    let inside_ws = ws.join("notes/plan.md");
    std::fs::write(&inside_ws, "# Release Plan\n\nSteps.\n").expect("inside");
    let m_ws = run_ingest(&ws, std::slice::from_ref(&inside_ws), &[], &[], None, false)
        .expect("stage inside");
    let row_ws = match &m_ws.rows[0] {
        ManifestRow::Staged(s) => s,
        ManifestRow::Skipped(_) => panic!("expected staged inside"),
    };
    assert_eq!(row_ws.resource, "workspace/notes/plan.md");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn outbox_prunes_stale_files_dedupes_inputs_skips_non_md_and_rejects_overlap() {
    let dir = scratch("ingest-hygiene");
    let docs = dir.join("docs");
    let ws = dir.join("ws");
    std::fs::create_dir_all(&docs).expect("docs");
    std::fs::create_dir_all(&ws).expect("ws");
    std::fs::write(docs.join("keep.md"), "# Keep Spec\n\nBody.\n").expect("keep");
    std::fs::write(docs.join("drop.md"), "# Drop Spec\n\nBody.\n").expect("drop");
    std::fs::write(docs.join("design.pdf"), b"%PDF-1.4 stub").expect("pdf");

    // Duplicate directory + overlapping single file deduplicate; non-md emits a skip row.
    let m1 = run_ingest(
        &ws,
        &[docs.join("keep.md")],
        &[docs.clone(), docs.clone()],
        &[],
        None,
        false,
    )
    .expect("run 1");
    assert_eq!(m1.accepted, 2, "duplicate inputs must dedupe");
    assert_eq!(m1.skipped, 1, "non-md binary in dir must emit skip row");
    let dropped_staged = m1
        .rows
        .iter()
        .filter_map(|r| match r {
            ManifestRow::Staged(s) if s.concept_id.contains("drop-spec") => {
                Some(m1.workspace.join(&s.staged_path))
            }
            _ => None,
        })
        .next()
        .expect("drop staged path");
    assert!(dropped_staged.exists());

    // Removing drop.md prunes its stale staged file from the outbox on the next run.
    std::fs::remove_file(docs.join("drop.md")).expect("rm drop");
    let m2 = run_ingest(&ws, &[], std::slice::from_ref(&docs), &[], None, false).expect("run 2");
    assert_eq!(m2.accepted, 1);
    assert!(!dropped_staged.exists(), "stale outbox file must be pruned");

    // An outbox that never held a manifest is not cairn's to prune.
    let foreign = dir.join("foreign-outbox");
    std::fs::create_dir_all(foreign.join("knowledge")).expect("foreign outbox");
    let note = foreign.join("knowledge").join("notes.md");
    std::fs::write(&note, "# Notes\n\nHand-written.\n").expect("note");
    run_ingest(
        &ws,
        &[],
        std::slice::from_ref(&docs),
        &[],
        Some(&foreign),
        false,
    )
    .expect("stage into a foreign outbox");
    assert!(
        note.exists(),
        "a pre-existing file must survive the first staging run"
    );
    assert!(foreign.join("manifest.json").exists());

    // Overlapping outbox inside scanned dir or .knowledge is rejected.
    let inside_docs = docs.join("outbox");
    assert!(
        run_ingest(
            &ws,
            &[],
            std::slice::from_ref(&docs),
            &[],
            Some(&inside_docs),
            false
        )
        .is_err(),
        "outbox overlapping scanned dir must be refused"
    );
    let live_bundle = ws.join(".knowledge");
    std::fs::create_dir_all(&live_bundle).expect("bundle dir");
    assert!(
        run_ingest(
            &ws,
            &[],
            std::slice::from_ref(&docs),
            &[],
            Some(&live_bundle),
            false
        )
        .is_err(),
        "outbox overlapping .knowledge bundle must be refused"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[cfg(unix)]
#[test]
fn dir_walk_skips_symlink_loops() {
    let dir = scratch("ingest-symlink");
    let docs = dir.join("docs");
    let ws = dir.join("ws");
    std::fs::create_dir_all(&docs).expect("docs");
    std::fs::create_dir_all(&ws).expect("ws");
    std::fs::write(docs.join("only.md"), "# Only Doc\n\nBody.\n").expect("only");
    std::os::unix::fs::symlink(".", docs.join("loop")).expect("symlink");

    let manifest =
        run_ingest(&ws, &[], std::slice::from_ref(&docs), &[], None, false).expect("stage");
    assert_eq!(
        manifest.accepted, 1,
        "symlink loop must not duplicate files"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn adr_supersede_resolves_against_existing_store() {
    let dir = scratch("ingest-adr-store");
    let ws = dir.join("ws");
    let adr_dir = ws.join("docs/adr");
    std::fs::create_dir_all(&adr_dir).expect("adr dir");
    let adr1 = adr_dir.join("001-auth.md");
    let adr2 = adr_dir.join("002-session.md");
    let adr3 = adr_dir.join("003-missing-ref.md");
    std::fs::write(&adr1, "# ADR 001 Auth\n\nInitial auth.\n").expect("adr1");
    std::fs::write(
        &adr2,
        "# ADR 002 Session\n\nSupersedes ADR-001 with rotating sessions.\n",
    )
    .expect("adr2");
    std::fs::write(
        &adr3,
        "# ADR 003 Orphan\n\nSupersedes ADR-999 which does not exist.\n",
    )
    .expect("adr3");

    let conn = mem_db();
    let bundle = Bundle::new(dir.join("knowledge"));

    // Run 1: ingest only ADR 001.
    let m1 = run_ingest(&ws, std::slice::from_ref(&adr1), &[], &[], None, false).expect("stage 1");
    let r1 = execute_manifest(&m1, &conn, &bundle, &ws, None).expect("exec 1");
    assert_eq!(r1.written.len(), 1);
    let adr1_id = r1.written[0].clone();

    // Run 2: ingest only ADR 002, which supersedes ADR 001 already in the store.
    let m2 = run_ingest(&ws, std::slice::from_ref(&adr2), &[], &[], None, false).expect("stage 2");
    let r2 = execute_manifest(&m2, &conn, &bundle, &ws, None).expect("exec 2");
    assert_eq!(r2.written.len(), 1);
    let adr2_id = r2.written[0].clone();
    let stored_adr2 = bundle.read_concept(&adr2_id).expect("read adr2");
    let rels = crate::tasks::normalize_relationships(stored_adr2.ext("relates_to"));
    let has_supersedes = rels.iter().any(|entry| {
        matches!(
            entry,
            Yaml::Hash(h)
                if h.get(&ys("concept_id")) == Some(&ys(adr1_id.clone()))
                    && h.get(&ys("relation")) == Some(&ys("supersedes"))
        )
    });
    assert!(
        has_supersedes,
        "ADR 002 must resolve supersedes edge against existing ADR 001 ({adr1_id}); got {rels:?}"
    );
    assert!(
        r2.index_edges >= 1,
        "index must record resolved supersede edge"
    );

    // Run 3: ADR 003 references non-existent ADR-999 -> dangling pointer predicted & reported.
    let m3 = run_ingest(&ws, std::slice::from_ref(&adr3), &[], &[], None, false).expect("stage 3");
    let predicted = predict_dangling(&bundle, &m3);
    assert!(
        predicted.iter().any(|p| p.concept_id.contains("999")),
        "dry-run dangling forecast must warn on missing ADR-999: {predicted:?}"
    );
    let r3 = execute_manifest(&m3, &conn, &bundle, &ws, None).expect("exec 3");
    assert!(
        r3.dangling_pointers
            .iter()
            .any(|p| p.concept_id.contains("999")),
        "execute report must warn on missing ADR-999: {:?}",
        r3.dangling_pointers
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn execute_manifest_links_what_the_documents_name_and_queues_no_task() {
    let dir = scratch("ingest-links");
    let docs = dir.join("docs");
    let ws = dir.join("ws");
    std::fs::create_dir_all(&docs).expect("docs");
    std::fs::create_dir_all(&ws).expect("ws");
    std::fs::write(
        docs.join("pay.md"),
        "---\nrelates_to: [missing-doc]\n---\n\n# Payments\n\nMoney goes back through `refund_order`.\n",
    )
    .expect("pay");
    std::fs::write(docs.join("mail.md"), "# Mail\n\nNo name here.\n").expect("mail");
    let manifest =
        run_ingest(&ws, &[], std::slice::from_ref(&docs), &[], None, false).expect("stage");

    let conn = mem_db();
    conn.execute_batch(
        "INSERT INTO repos (id, name, path) VALUES ('', 'w', '.');
         INSERT INTO files (id, repo_id, path, language, hash)
             VALUES ('f', '', 'src/pay.py', 'python', 'h');
         INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start)
             VALUES ('s', 'f', 'refund_order', 'refund_order', 'function', 1);",
    )
    .expect("code");
    let bundle = Bundle::new(dir.join("knowledge"));
    for (id, resource, target) in [
        ("knowledge/spec/old", "a/rules.md", "knowledge/spec/gone"),
        ("knowledge/spec/other", "b/rules.md", "rules.md"),
        ("memory/tribal/note", "c/note.md", "knowledge/spec/gone"),
    ] {
        let text = format!(
            "---\ntype: Knowledge-Doc\nresource: {resource}\nrelates_to: [{target}]\n---\n\nStored.\n"
        );
        let file = bundle.root.join(format!("{id}.md"));
        std::fs::create_dir_all(file.parent().expect("parent")).expect("folder");
        std::fs::write(file, text).expect("stored entry");
    }
    let report = execute_manifest(&manifest, &conn, &bundle, &ws, None).expect("execute");

    assert_eq!((report.index_edges, report.index_doc_refs), (0, 1));
    assert_eq!(report.doc_link_tasks, 0);
    assert!(tools_km::doc_link_tasks(&bundle).is_empty());
    let dangling: Vec<&str> = report
        .dangling_pointers
        .iter()
        .map(|p| p.concept_id.as_str())
        .collect();
    assert_eq!(dangling, ["knowledge/spec/gone", "rules.md", "missing-doc"]);
    let linked: String = conn
        .query_row("SELECT name FROM knowledge_code_links", [], |r| r.get(0))
        .expect("code link");
    assert_eq!(linked, "refund_order");
    std::fs::remove_dir_all(&dir).ok();
}
