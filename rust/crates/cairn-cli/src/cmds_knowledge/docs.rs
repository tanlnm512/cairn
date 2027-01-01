//! `cairn knowledge` document commands: add, show, list, remove, graph reads, export, validate, ingest.

use super::helpers::{
    add_replaces, cli_err, ensure_knowledge, knowledge_bundle, knowledge_path_arg,
    open_db_existing, open_db_reader, open_db_writable, open_failed, require_db_dir,
    resolve_bundle, resolve_lenient, round3_text, usage_error, yaml_scalar_text,
};
use super::import::{USAGE, writable_bundle};
use super::wiki_documents::{print_text, wiki_remove, wiki_show};
use crate::cli_paths::db_path;
use crate::concept_source::BundleConcepts;
use crate::display;
use crate::json_compat;
use crate::store_paths::db_dir;
use crate::store_paths::{conn_store_workspace, resolve_store};
use crate::targz::io_at;
use crate::ui;
use cairn_query::ingest::{self, DanglingPointer};
use cairn_query::textfmt::{os_error_text, title_bool};
use cairn_query::tools_km::{self, Bundle, Concept, DOCUMENT_PAGES_PREFIX};
use cairn_query::tools_search::{self, EffectiveBackend};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;
use yaml_rust2::Yaml;

#[allow(clippy::too_many_arguments)]
pub(super) fn knowledge_add(
    file: Option<&str>,
    body_text: Option<&str>,
    title: &str,
    doc_type: &str,
    tags: &str,
    affects: &str,
    affects_modules: &str,
    epic: &str,
    resource: &str,
    description: Option<&str>,
) -> ExitCode {
    let body = if let Some(path) = file {
        match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) => return cli_err(&e.to_string()),
        }
    } else if let Some(text) = body_text {
        text.to_string()
    } else {
        return cli_err("--file or --body required.");
    };
    let paths = resolve_store(None);
    if paths.ensure().is_err() {
        return cli_err("could not create the store directories");
    }
    let bundle = resolve_bundle(&paths.knowledge);
    let replaced = add_replaces(&bundle, title, doc_type);
    let cid = match tools_km::add_document(
        &bundle,
        title,
        &body,
        doc_type,
        tools_km::split_csv(tags),
        tools_km::split_csv(affects_modules),
        tools_km::split_csv(affects),
        if resource.is_empty() {
            None
        } else {
            Some(resource)
        },
        None,
        if epic.is_empty() { None } else { Some(epic) },
        None,
        description,
        "manual",
    ) {
        Ok(cid) => cid,
        Err(e) => return cli_err(&e.0),
    };
    let note = if replaced {
        " (replaced an existing document with the same title and doc_type)"
    } else {
        ""
    };
    say(&format!("Stored: {cid}{note}"), 0);
    ExitCode::SUCCESS
}

pub(super) fn say(text: &str, hang: usize) {
    for line in ui::wrap(text, hang, display::layout_width()) {
        println!("{line}");
    }
}

pub(super) fn title_or_id<'a>(title: Option<&'a str>, id: &'a str) -> &'a str {
    title.filter(|title| !title.is_empty()).unwrap_or(id)
}

/// The title and id fields of a row; an entry without a title shows its id once.
pub(super) fn title_and_id(title: Option<&str>, id: &str) -> String {
    let title = title_or_id(title, id);
    if title == id {
        id.to_string()
    } else {
        format!("{title}  {id}")
    }
}

const PAGE_TYPE: &str = "page";

fn folder_type(concept_id: &str) -> &str {
    match concept_id.split('/').collect::<Vec<_>>()[..] {
        [_, folder, _, ..] => folder,
        _ => "",
    }
}

fn document_pages(bundle: &Bundle) -> Vec<Concept> {
    bundle
        .list_concepts(Some(DOCUMENT_PAGES_PREFIX))
        .iter()
        .filter_map(|id| bundle.read_concept(id).ok())
        .collect()
}

pub(super) fn knowledge_list(
    doc_type: Option<&str>,
    status: Option<&str>,
    tag: Option<&str>,
    as_json: bool,
    db: Option<&str>,
    knowledge: Option<&str>,
) -> ExitCode {
    let bundle = knowledge_bundle(knowledge, db);
    let pages_only = doc_type == Some(PAGE_TYPE);
    let docs = if pages_only {
        Vec::new()
    } else {
        tools_km::list_documents(&bundle, doc_type, status, tag)
    };
    // A page has no status and no tags, so those filters match none.
    let wants_pages = status.is_none() && tag.is_none() && (doc_type.is_none() || pages_only);
    let pages = if wants_pages {
        document_pages(&bundle)
    } else {
        Vec::new()
    };
    let id_of = |c: &Concept| tools_km::normalize_doc_id(&bundle, &c.concept_id);
    if as_json {
        let doc_rows = docs.iter().map(|c| {
            let concept_id = id_of(c);
            json!({
                "concept_id": concept_id,
                "title": c.title,
                "doc_type": folder_type(&concept_id),
                "doc_status": c.ext("doc_status").map(json_compat::yaml_to_value).unwrap_or(Value::Null),
            })
        });
        let page_rows = pages.iter().map(|c| {
            json!({
                "concept_id": id_of(c),
                "title": c.title,
                "doc_type": PAGE_TYPE,
                "doc_status": null,
            })
        });
        let rows: Vec<Value> = doc_rows.chain(page_rows).collect();
        println!("{}", json_compat::dumps(&Value::Array(rows)));
        return ExitCode::SUCCESS;
    }
    if docs.is_empty() && pages.is_empty() {
        say("No knowledge documents found.", 0);
        return ExitCode::SUCCESS;
    }
    let line = |mark: &str, c: &Concept| {
        let id = id_of(c);
        println!("{mark}  {}", title_and_id(c.title.as_deref(), &id));
    };
    for c in &docs {
        line(c.ext_str("doc_status").unwrap_or("?"), c);
    }
    for c in &pages {
        line(PAGE_TYPE, c);
    }
    ExitCode::SUCCESS
}

pub(super) fn knowledge_show(doc_id: &str, db: Option<&str>, knowledge: Option<&str>) -> ExitCode {
    if doc_id.starts_with(DOCUMENT_PAGES_PREFIX) {
        return wiki_show(doc_id, db, knowledge);
    }
    let bundle = knowledge_bundle(knowledge, db);
    let concept = match resolve_or_exit(&bundle, doc_id) {
        Ok(concept) => concept,
        Err(code) => return code,
    };
    let concept_id = tools_km::normalize_doc_id(&bundle, &concept.concept_id);
    let doc_type = Some(folder_type(&concept_id)).filter(|t| !t.is_empty());
    let title = title_or_id(concept.title.as_deref(), &concept_id);
    println!("{}", ui::heading(title));
    let kind = format!(
        "{} · {}",
        doc_type.unwrap_or("?"),
        concept.ext_str("doc_status").unwrap_or("?")
    );
    if title == concept_id {
        println!("{kind}");
    } else {
        println!("{concept_id} · {kind}");
    }
    if !concept.tags.is_empty() {
        println!("Tags: {}", concept.tags.join(", "));
    }
    if let Some(resource) = concept.resource.as_deref().filter(|uri| !uri.is_empty()) {
        println!("Resource: {resource}");
    }
    println!();
    print_text(&concept.body);
    ExitCode::SUCCESS
}

pub(super) fn knowledge_impact(query: &str, db: Option<&str>, limit: i64) -> ExitCode {
    let bundle = knowledge_bundle(None, db);
    if !bundle.root.exists() {
        say(&format!("No knowledge documents matching '{query}'."), 0);
        return ExitCode::SUCCESS;
    }
    let conn = match open_db_reader(db) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    let results = match tools_km::search_knowledge_docs(&conn, &bundle, query, limit as usize) {
        Ok(rows) => rows,
        Err(e) => return cli_err(&e.0),
    };
    if results.is_empty() {
        say(&format!("No knowledge documents matching '{query}'."), 0);
        return ExitCode::SUCCESS;
    }
    println!("{}", ui::heading(&format!("Knowledge impact: '{query}'")));
    for r in &results {
        println!(
            "  {}  {}",
            r.provenance,
            title_and_id(Some(&r.title), &r.concept_id)
        );
        if !r.affects_repos.is_empty() {
            println!("    affects_repos: {}", r.affects_repos.join(", "));
        }
        for (repo, deps) in &r.graph_deps {
            let Yaml::Hash(hash) = deps else {
                continue;
            };
            if let Some(err) = hash.get(&Yaml::String("error".into())) {
                println!(
                    "    {repo} → graph lookup failed: {}",
                    yaml_scalar_text(err).unwrap_or_default()
                );
                continue;
            }
            let dep_repos: Vec<String> = match hash.get(&Yaml::String("dependencies".into())) {
                Some(Yaml::Array(items)) => items
                    .iter()
                    .filter_map(|d| match d {
                        Yaml::Hash(dh) => dh
                            .get(&Yaml::String("repo".into()))
                            .and_then(yaml_scalar_text)
                            .filter(|s| !s.is_empty()),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            };
            if !dep_repos.is_empty() {
                println!("    {repo} → depends on: {}", dep_repos.join(", "));
            } else {
                println!("    {repo} → no cross-repo dependencies in the graph.");
            }
        }
    }
    ExitCode::SUCCESS
}

pub(super) fn knowledge_islands(as_json: bool, db: Option<&str>) -> ExitCode {
    let bundle = knowledge_bundle(None, db);
    if !bundle.root.exists() {
        if as_json {
            println!("[]");
        } else {
            say("No knowledge store; nothing to inspect.", 0);
        }
        return ExitCode::SUCCESS;
    }
    let conn = match open_db_reader(db) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    let islands = tools_km::doc_islands(&conn, &bundle);
    if as_json {
        let rows: Vec<Value> = islands
            .iter()
            .map(|members| {
                json!({
                    "members": members,
                    "task_id": null,
                    "task_status": null,
                })
            })
            .collect();
        println!("{}", json_compat::dumps(&Value::Array(rows)));
        return ExitCode::SUCCESS;
    }
    if islands.is_empty() {
        say("No islands: every knowledge doc is connected.", 0);
        return ExitCode::SUCCESS;
    }
    let noun = ui::plural(islands.len(), "island", "islands");
    println!(
        "{}",
        ui::heading(&format!("{} {noun} worth linking", islands.len()))
    );
    for members in &islands {
        println!(
            "  {}  [not linked; see `cairn knowledge suggest`]",
            members.join(" + ")
        );
    }
    ExitCode::SUCCESS
}

fn resolve_or_exit(bundle: &Bundle, doc_id: &str) -> Result<Concept, ExitCode> {
    match tools_km::resolve_knowledge_doc(bundle, doc_id) {
        Ok(Some(concept)) => Ok(concept),
        Ok(None) => Err(cli_err(&format!(
            "Unknown knowledge document: '{doc_id}'. \
             Run `cairn knowledge list` for stored doc ids."
        ))),
        Err(e) => Err(cli_err(&e.0)),
    }
}

pub(super) fn knowledge_chain(doc_id: &str, as_json: bool, db: Option<&str>) -> ExitCode {
    let bundle = knowledge_bundle(None, db);
    if resolve_or_exit(&bundle, doc_id).is_err() {
        return ExitCode::FAILURE;
    }
    let conn = match open_db_reader(db) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    let chain = match tools_km::supersede_chain(&conn, &bundle, doc_id) {
        Ok(Some(chain)) => chain,
        Ok(None) => {
            return cli_err(&format!(
                "Unknown knowledge document: '{doc_id}'. \
                 Run `cairn knowledge list` for stored doc ids."
            ));
        }
        Err(e) => return cli_err(&e.0),
    };
    if as_json {
        let rows: Vec<Value> = chain
            .iter()
            .map(|m| {
                json!({
                    "concept_id": m.concept_id,
                    "title": m.title,
                    "doc_status": m.doc_status,
                    "relation": m.relation,
                })
            })
            .collect();
        println!("{}", json_compat::dumps(&Value::Array(rows)));
        return ExitCode::SUCCESS;
    }
    let noun = ui::plural(chain.len(), "doc", "docs");
    let head = format!(
        "Supersede chain for '{doc_id}' ({} {noun}, oldest -> newest)",
        chain.len()
    );
    println!("{}", ui::heading(&head));
    for (pos, member) in chain.iter().enumerate() {
        let suffix = match &member.title {
            Some(title) if !title.is_empty() => format!("  {title}"),
            _ => String::new(),
        };
        println!("  {}. {}{suffix}", pos + 1, member.concept_id);
        if let Some(relation) = member.relation {
            println!("     -> {relation}");
        }
    }
    ExitCode::SUCCESS
}

pub(super) fn knowledge_remove(
    doc_id: &str,
    db: Option<&str>,
    knowledge: Option<&str>,
) -> ExitCode {
    if doc_id.starts_with(DOCUMENT_PAGES_PREFIX) {
        return wiki_remove(doc_id, db, knowledge);
    }
    let bundle = knowledge_bundle(knowledge, db);
    let db_file = db_path(db);
    if !bundle.root.exists() || !db_dir(&db_file).exists() {
        return cli_err(&format!("Not found: '{doc_id}'."));
    }
    let conn = match open_db_writable(&db_file) {
        Ok(conn) => conn,
        Err(e) => return open_failed(&db_file, e),
    };
    match tools_km::delete_document(&bundle, doc_id, Some(&conn), true) {
        Ok(true) => {
            say(&format!("Deleted knowledge document: {doc_id}"), 0);
            ExitCode::SUCCESS
        }
        Ok(false) => cli_err(&format!("Not found: '{doc_id}'.")),
        Err(e) => cli_err(&e.0),
    }
}

pub(super) fn knowledge_status(doc_id: &str, new_status: &str) -> ExitCode {
    let paths = resolve_store(None);
    let bundle = resolve_bundle(&paths.knowledge);
    match tools_km::update_status(&bundle, doc_id, new_status) {
        Ok(true) => {
            say(&format!("Updated '{doc_id}' status -> {new_status}"), 0);
            ExitCode::SUCCESS
        }
        Ok(false) => cli_err(&format!(
            "Not found, unknown status, or backward transition rejected: '{doc_id}' -> '{new_status}'."
        )),
        Err(e) => cli_err(&e.0),
    }
}

pub(super) fn knowledge_export(out_path: &str) -> ExitCode {
    let kn_dir = resolve_store(None).knowledge;
    if !kn_dir.exists() {
        say("Knowledge bundle directory does not exist.", 0);
        return ExitCode::SUCCESS;
    }
    let dst = PathBuf::from(out_path);
    if out_path.ends_with(".tar.gz") || out_path.ends_with(".tgz") || out_path.ends_with(".tar") {
        return export_tarball(&kn_dir, out_path, &dst);
    }
    export_directory(&kn_dir, &dst)
}

/// Whether `target` is the bundle, lies inside it, or contains it.
pub(super) fn export_overlaps(bundle: &Path, target: &Path) -> bool {
    let bundle = resolve_lenient(bundle);
    let target = resolve_lenient(target);
    target.starts_with(&bundle) || bundle.starts_with(&target)
}

fn refuse_overlapping_export(bundle: &Path, target: &Path) -> ExitCode {
    cli_err(&format!(
        "refusing to export: {} is, contains, or is inside the knowledge bundle at {}",
        target.display(),
        bundle.display()
    ))
}

fn export_tarball(kn_dir: &Path, out_path: &str, dst: &Path) -> ExitCode {
    if export_overlaps(kn_dir, dst) {
        return refuse_overlapping_export(kn_dir, dst);
    }
    if let Some(parent) = dst.parent()
        && let Err(e) = std::fs::create_dir_all(parent)
    {
        return cli_err(&format!(
            "could not create the export directory: {}",
            os_error_text(&e, &parent.display().to_string())
        ));
    }
    let written = if out_path.ends_with("gz") {
        crate::targz::write_tar_gz(kn_dir, ".knowledge", dst)
    } else {
        crate::targz::write_tar(kn_dir, ".knowledge", dst)
    };
    if let Err(e) = written {
        return cli_err(&format!("could not write the tarball: {e}"));
    }
    println!("Exported knowledge bundle tarball to {}", dst.display());
    ExitCode::SUCCESS
}

/// Copy the bundle beside the target, then swap it in; a target that overlaps
/// the bundle is refused before anything is created.
fn export_directory(kn_dir: &Path, dst: &Path) -> ExitCode {
    let target = dst.join(".knowledge");
    if export_overlaps(kn_dir, &target) {
        return refuse_overlapping_export(kn_dir, &target);
    }
    if let Err(e) = std::fs::create_dir_all(dst) {
        return cli_err(&format!(
            "could not create the export directory: {}",
            os_error_text(&e, &dst.display().to_string())
        ));
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let staging = dst.join(format!(".knowledge.{}.{nanos}.tmp", std::process::id()));
    let swapped = copy_tree(kn_dir, &staging)
        .and_then(|()| {
            if target.exists() {
                std::fs::remove_dir_all(&target)
            } else {
                Ok(())
            }
        })
        .and_then(|()| std::fs::rename(&staging, &target));
    if let Err(e) = swapped {
        let _ = std::fs::remove_dir_all(&staging);
        return cli_err(&format!("could not export the knowledge bundle: {e}"));
    }
    println!("Exported knowledge bundle directory to {}", dst.display());
    ExitCode::SUCCESS
}

/// Recursively copy `src` into `dst`: directories, files, and symlinks kept as
/// links; errors name the path they happened at.
fn copy_tree(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst).map_err(|e| io_at(&e, dst))?;
    for entry in std::fs::read_dir(src).map_err(|e| io_at(&e, src))? {
        let entry = entry.map_err(|e| io_at(&e, src))?;
        let path = entry.path();
        let target = dst.join(entry.file_name());
        let file_type = entry.file_type().map_err(|e| io_at(&e, src))?;
        if file_type.is_symlink() {
            copy_symlink(&path, &target)?;
        } else if file_type.is_dir() {
            copy_tree(&path, &target)?;
        } else {
            std::fs::copy(&path, &target).map_err(|e| io_at(&e, &target))?;
        }
    }
    Ok(())
}

/// Recreate the symlink `link` at `target`.
#[cfg(unix)]
fn copy_symlink(link: &Path, target: &Path) -> std::io::Result<()> {
    let original = std::fs::read_link(link).map_err(|e| io_at(&e, link))?;
    std::os::unix::fs::symlink(original, target).map_err(|e| io_at(&e, target))
}

/// Copy what the symlink `link` points to; links cannot be recreated here.
#[cfg(not(unix))]
fn copy_symlink(link: &Path, target: &Path) -> std::io::Result<()> {
    std::fs::copy(link, target)
        .map(|_| ())
        .map_err(|e| io_at(&e, target))
}

pub(super) fn validate_cmd(knowledge: Option<&str>) -> ExitCode {
    let knowledge_path = knowledge_path_arg(knowledge, None);
    let errors = tools_km::check_bundle(&knowledge_path);
    if errors.is_empty() {
        let conformant = format!(
            "OKF bundle at {} is conformant (0 errors).",
            knowledge_path.display()
        );
        say(&conformant, 0);
        return ExitCode::SUCCESS;
    }
    let noun = ui::plural(errors.len(), "error", "errors");
    println!(
        "{}",
        ui::heading(&format!("{} conformance {noun}", errors.len()))
    );
    for e in &errors {
        println!("  {e}");
    }
    // Exit non-zero so CI/scripts can detect conformance failure.
    ExitCode::FAILURE
}

fn set_extension(ext: &mut Vec<(String, Yaml)>, key: &str, value: Yaml) {
    match ext.iter_mut().find(|(k, _)| k == key) {
        Some(slot) => slot.1 = value,
        None => ext.push((key.to_string(), value)),
    }
}

pub(super) fn validate_paths_cmd(
    db: Option<&str>,
    knowledge: Option<&str>,
    mark: bool,
) -> ExitCode {
    let bundle = knowledge_bundle(knowledge, db);
    let conn = match open_db_reader(db) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    let stale = tools_km::validate_paths_stale(&conn, &bundle);
    if stale.is_empty() {
        say("All concepts have valid references (0 stale).", 0);
        return ExitCode::SUCCESS;
    }

    let action = if mark { "marked" } else { "found" };
    let count = if mark {
        mark_stale(&bundle, &stale)
    } else {
        stale.len()
    };
    let noun = ui::plural(count, "concept", "concepts");
    println!("{}", ui::heading(&format!("{action} {count} stale {noun}")));
    for entry in &stale {
        println!(
            "  [STALE] {}  (verified: {})",
            entry.concept_id,
            round3_text(entry.verified)
        );
    }
    // Exit non-zero so CI/scripts can detect stale concepts.
    ExitCode::FAILURE
}

/// Set `stale: true` on each stale concept under the bundle lock; the number
/// of concepts carrying the flag afterwards.
fn mark_stale(bundle: &Bundle, stale: &[tools_km::StaleConcept]) -> usize {
    let _lock = match bundle.lock() {
        Ok(lock) => lock,
        Err(e) => {
            ui::error(&format!("not marked: {}", e.0));
            return 0;
        }
    };
    let mut marked = 0usize;
    for entry in stale {
        // read_concept keys the concept by its resolved file path; restore the
        // bundle-relative id so the write lands on the listed file.
        let written = bundle
            .read_concept(&entry.concept_id)
            .and_then(|mut concept| {
                concept.concept_id = entry.concept_id.clone();
                if concept.ext_bool("stale") == Some(true) {
                    return Ok(());
                }
                set_extension(&mut concept.extensions, "stale", Yaml::Boolean(true));
                bundle.write_concept(&mut concept)
            });
        match written {
            Ok(()) => marked += 1,
            Err(e) => ui::error(&format!("not marked: {}", e.0)),
        }
    }
    marked
}

const MISSING_SECTIONS: &str = "Missing required section(s): ";

/// A critic finding with its counted noun in the number of its count.
fn counted_finding(finding: &str) -> String {
    if let Some(headings) = finding.strip_prefix(MISSING_SECTIONS) {
        let noun = ui::plural(headings.split(", ").count(), "section", "sections");
        return format!("Missing required {noun}: {headings}");
    }
    let one_ref = finding.contains("(1 backtick ref(s)");
    let noun = if one_ref { "ref" } else { "refs" };
    finding.replacen("ref(s)", noun, 1)
}

pub(super) fn verify_cmd(doc_path: &str, db: Option<&str>, knowledge: Option<&str>) -> ExitCode {
    let bundle = knowledge_bundle(knowledge, db);
    let conn = match open_db_reader(db) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    let concept = match bundle.concept_file(doc_path) {
        Err(e) => {
            ui::error(&format!("cannot read '{}': {}", ui::whole(doc_path), e.0));
            return ExitCode::from(2);
        }
        Ok(path) => match std::fs::read_to_string(&path) {
            Err(e) => {
                ui::error(&format!(
                    "cannot read '{}': {}",
                    ui::whole(doc_path),
                    os_error_text(&e, path.to_string_lossy().as_ref())
                ));
                return ExitCode::from(2);
            }
            Ok(text) => {
                Concept::from_text(&text, path.with_extension("").to_string_lossy().to_string())
            }
        },
    };
    let result = match tools_km::critic_concept(&concept, &conn) {
        Ok(result) => result,
        Err(e) => return cli_err(&e.0),
    };
    let status = if result.passed { "OK" } else { "FAIL" };
    let verdict = format!(
        "[{status}] {doc_path} (quality={:.2})",
        result.quality_score
    );
    say(&verdict, 2);
    for e in &result.errors {
        println!("  error: {}", counted_finding(e));
    }
    for w in &result.warnings {
        println!("  warn: {}", counted_finding(w));
    }
    // Non-zero exit on blocking errors so scripts/CI can detect a failed verify.
    if !result.passed {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// Dangling-pointer warning rendering shared by rebuild and ingest; `targets` names what was searched.
pub(super) fn echo_dangling_warnings(items: &[DanglingPointer], targets: (&str, &str)) {
    let (one, many) = targets;
    for item in items {
        match &item.candidates {
            Some(candidates) => ui::warning(&format!(
                "{} declares relates_to '{}' matching multiple {many} ({}); \
                 ambiguous pointer, kept in frontmatter, not indexed.",
                item.doc_id,
                item.concept_id,
                candidates.join(", ")
            )),
            None => ui::warning(&format!(
                "{} declares relates_to '{}' matching no {one} or resource path; \
                 kept in frontmatter, not indexed.",
                item.doc_id, item.concept_id
            )),
        }
    }
}

/// The plain-text progress bar's 0.5s draw throttle.
struct ThrottledBar {
    description: &'static str,
    t0: Instant,
    last_draw: Instant,
}

impl ThrottledBar {
    fn new(description: &'static str) -> Self {
        let now = Instant::now();
        Self {
            description,
            t0: now,
            last_draw: now,
        }
    }

    fn draw(&mut self, completed: usize, total: usize) {
        crate::cmds_lifecycle::plain_progress_draw(
            self.description,
            completed,
            total,
            self.t0.elapsed().as_secs_f64(),
            ui::plural(total, "doc", "docs"),
        );
    }

    fn maybe_draw(&mut self, completed: usize, total: usize) {
        if self.last_draw.elapsed().as_secs_f64() >= 0.5 {
            self.last_draw = Instant::now();
            self.draw(completed, total);
        }
    }
}

pub(super) fn knowledge_embed(db: Option<&str>, batch_size: i64) -> ExitCode {
    let env = tools_search::semantic_env();
    if env.backend == EffectiveBackend::Unavailable {
        return cli_err(&format!(
            "Semantic backend unavailable. {}",
            tools_search::install_hint()
        ));
    }
    let Ok(db_file) = require_db_dir(db) else {
        return ExitCode::FAILURE;
    };
    let bundle = match ensure_knowledge(db) {
        Ok(bundle) => bundle,
        Err(code) => return code,
    };
    let conn = match open_db_writable(&db_file) {
        Ok(conn) => conn,
        Err(e) => return open_failed(&db_file, e),
    };
    let model = match cairn_build::embeddings::current_model() {
        Ok(model) => model,
        Err(e) => return cli_err(&e),
    };
    say(&format!("Embedding knowledge docs with {model}"), 0);

    let timer = Instant::now();
    let mut bar = ThrottledBar::new("Embedding docs");
    bar.draw(0, 0);
    let mut state = (0usize, 0usize);
    let summary = match cairn_build::embeddings::embed_knowledge(
        &conn,
        &BundleConcepts(&bundle),
        batch_size.max(1) as usize,
        |done, total| {
            state = (done, total);
            bar.maybe_draw(done, total);
        },
    ) {
        Ok(summary) => summary,
        Err(message) => {
            // A deliberate embed abort is a CLI error, not a traceback.
            return cli_err(&message);
        }
    };
    let _ = state;
    bar.draw(state.0, state.1);
    println!();
    let elapsed = timer.elapsed().as_secs_f64();
    let width = display::layout_width();
    let embedded = crate::cmds_core::fmt_int(summary.embedded as i64);
    let skipped = crate::cmds_core::fmt_int(summary.skipped as i64);
    let noun = ui::plural(summary.embedded, "doc", "docs");
    let done = format!("Embedded {embedded} {noun} in {elapsed:.1}s");
    for line in ui::status(ui::Mark::Ok, &done, width) {
        println!("{line}");
    }
    let counts = [("embedded", embedded), ("skipped", skipped)];
    for line in ui::rows(&counts, 2, width) {
        println!("{line}");
    }
    ExitCode::SUCCESS
}

/// A relationship entry's field as text.
fn rel_field(entry: &Yaml, key: &str) -> String {
    match entry {
        Yaml::Hash(h) => h
            .get(&tools_km::ys(key))
            .and_then(|v| match v {
                Yaml::String(s) => Some(s.clone()),
                _ => None,
            })
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// Stage sources into the outbox; with `do_ingest`, write the accepted rows
/// into an existing store and report the verification legs.
#[allow(clippy::too_many_arguments)]
pub(super) fn knowledge_ingest(
    files: &[String],
    dirs: &[String],
    repos: &[String],
    do_ingest: bool,
    include_drafts: bool,
    outbox: Option<&str>,
    db: Option<&str>,
    knowledge: Option<&str>,
) -> ExitCode {
    if files.is_empty() && dirs.is_empty() && repos.is_empty() {
        return usage_error(USAGE, "--file, --dir, or --repo required.");
    }
    for (flag, paths) in [("--file", files), ("--dir", dirs), ("--repo", repos)] {
        for path in paths {
            if !Path::new(path).exists() {
                return usage_error(
                    USAGE,
                    &format!("Invalid value for '{flag}': Path '{path}' does not exist."),
                );
            }
        }
    }
    let workspace = crate::store_paths::resolve_workspace(None);
    let file_paths: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
    let dir_paths: Vec<PathBuf> = dirs.iter().map(PathBuf::from).collect();
    let repo_paths: Vec<PathBuf> = repos.iter().map(PathBuf::from).collect();
    // Staging resolves ADR pointers against the bundle the approved run writes to.
    let knowledge_dir = knowledge_path_arg(knowledge, db);
    let existing_bundle = knowledge_dir
        .is_dir()
        .then(|| resolve_bundle(&knowledge_dir));
    let manifest = match ingest::run_ingest_with_bundle(
        &workspace,
        &file_paths,
        &dir_paths,
        &repo_paths,
        outbox.map(Path::new),
        include_drafts,
        existing_bundle.as_ref(),
    ) {
        Ok(manifest) => manifest,
        Err(e) => {
            ui::error(&format!("{e}."));
            return ExitCode::FAILURE;
        }
    };

    let mut verification_failed: Option<String> = None;
    let dangling: Vec<DanglingPointer> = if do_ingest && manifest.accepted > 0 {
        let db_file = db_path(db);
        // An approved run writes into a built store; never fabricate one.
        let conn = match open_db_existing(&db_file) {
            Ok(conn) => conn,
            Err(code) => return code,
        };
        let bundle = match writable_bundle(knowledge, db) {
            Ok(bundle) => bundle,
            Err(code) => return code,
        };
        let embed_available = tools_search::semantic_env().backend != EffectiveBackend::Unavailable;
        if !embed_available {
            ui::warning(&format!(
                "semantic backend unavailable; the documents are stored without \
                 embeddings. {}",
                tools_search::install_hint()
            ));
        }
        let embed_pass = |conn: &Connection, bundle: &Bundle| -> Result<usize, String> {
            cairn_build::embeddings::embed_knowledge(conn, &BundleConcepts(bundle), 32, |_, _| {})
                .map(|summary| summary.embedded)
        };
        let embed: Option<&ingest::EmbedPass> = embed_available.then_some(&embed_pass);
        let store_workspace = conn_store_workspace(&db_file.to_string_lossy());
        let report = match ingest::execute_manifest(
            &manifest,
            &conn,
            &bundle,
            Path::new(&store_workspace),
            embed,
        ) {
            Ok(report) => report,
            Err(e) => return cli_err(&e.0),
        };
        let embed_note = report
            .embedded
            .map(|n| format!(", embedded {n}"))
            .unwrap_or_default();
        let written = report.written.len();
        let noun = ui::plural(written, "document", "documents");
        say(
            &format!("Wrote {written} {noun} to the store{embed_note}."),
            0,
        );
        // Verify legs in the report's insertion order; any False leg fails.
        let mut legs: Vec<(&str, String, bool)> = vec![
            ("index_edges", report.index_edges.to_string(), false),
            ("index_doc_refs", report.index_doc_refs.to_string(), false),
            ("verified_refs", report.verified_refs.to_string(), false),
            ("doc_link_tasks", report.doc_link_tasks.to_string(), false),
            ("store_count", report.store_count.to_string(), false),
            ("expected_count", report.expected_count.to_string(), false),
            (
                "count_ok",
                title_bool(report.count_ok).to_string(),
                !report.count_ok,
            ),
            (
                "smoke_search_hit",
                title_bool(report.smoke_search_hit).to_string(),
                !report.smoke_search_hit,
            ),
            (
                "validate_ok",
                title_bool(report.validate_ok).to_string(),
                !report.validate_ok,
            ),
            ("validate_errors", report.validate_errors.to_string(), false),
            ("validate_message", report.validate_message.clone(), false),
        ];
        if let Some(err) = &report.embed_error {
            legs.insert(4, ("embed_error", err.clone(), true));
        }
        let mut failed: Vec<&str> = Vec::new();
        for (key, value, is_false) in &legs {
            println!("  {key}: {value}");
            if *is_false {
                failed.push(key);
            }
        }
        if !failed.is_empty() {
            verification_failed = Some(failed.join(", "));
        }
        report.dangling_pointers
    } else {
        if do_ingest {
            say("Nothing to ingest: no accepted document to write.", 0);
        }
        // Dry run: predict pointers that will never index before writing.
        let bundle = knowledge_bundle(knowledge, db);
        ingest::predict_dangling(&bundle, &manifest)
    };

    let noun = ui::plural(manifest.accepted, "document", "documents");
    say(
        &format!(
            "Staged {} {noun}, skipped {}.",
            manifest.accepted, manifest.skipped
        ),
        0,
    );
    for row in &manifest.rows {
        match row {
            ingest::ManifestRow::Skipped(s) => {
                println!("  skipped: {} ({})", s.source_path, s.skip);
            }
            ingest::ManifestRow::Staged(r) => {
                let status = if r.doc_status == "active" {
                    String::new()
                } else {
                    format!(" [{}]", r.doc_status)
                };
                println!("  staged: {} -> {}{status}", r.source_path, r.concept_id);
                for rel in &r.relationships {
                    println!(
                        "    {}: {} ({})",
                        rel_field(rel, "relation"),
                        rel_field(rel, "concept_id"),
                        rel_field(rel, "kind")
                    );
                }
            }
        }
    }
    echo_dangling_warnings(&dangling, ("knowledge document", "knowledge documents"));
    println!("Outbox: {}", manifest.workspace.display());
    if let Some(failed) = verification_failed {
        ui::error(&format!("post-ingest verification failed ({failed})."));
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
