//! `cairn knowledge import`: document pages, typed knowledge documents or the staged review.

use std::cell::LazyCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use cairn_build::embeddings::{ConceptSource, ConceptText, embed_knowledge};
use cairn_query::entry_links::read::{Linked, neighbours};
use cairn_query::entry_links::update::compute;
use cairn_query::textfmt::os_error_text;
use cairn_query::tools_documents::import::OutcomeKind;
use cairn_query::tools_km::{self, Bundle};
use cairn_query::tools_search::{self, EffectiveBackend};

use super::args::ImportArgs;
use super::docs::{knowledge_ingest, say};
use super::helpers::{
    cli_err, ensure_knowledge, knowledge_bundle, open_db_read_only, open_db_writable, unique_slug,
    usage_error,
};
use super::wiki_documents::{import_pages, import_request};
use crate::concept_source::BundleConcepts;
use crate::link_update::{self, Event};
use crate::store_paths::conn_store_workspace;
use crate::ui;

pub(super) const USAGE: &str = "knowledge import [OPTIONS] [PATH]";
const IMPORT_MAX_FILE_SIZE: u64 = 10 * 1024 * 1024;
const KNOWLEDGE_PREFIX: &str = "knowledge/";
/// Bounds the walk behind a link to a large tree, or behind links that lead back to their folder.
const LINKED_ENTRY_LIMIT: usize = 10_000;
const UNSURE_DOCUMENT: &str = "a file behind a link may own its knowledge document, so nothing \
     was changed; replace each link with copies of the files --type imported through it (remove a \
     link that gave none), then import again";

/// Which of the three imports the arguments ask for.
pub(super) enum Form<'a> {
    Pages(&'a str),
    Typed(&'a str),
    Staged,
}

pub(super) fn import_form(args: &ImportArgs) -> Result<Form<'_>, String> {
    let pages = first_given(&[("--dry-run", args.dry_run), ("--no-redact", args.no_redact)]);
    let typed = first_given(&[
        ("--type", args.doc_type.is_some()),
        ("--tags", args.tags.is_some()),
        ("--affects", args.affects.is_some()),
    ]);
    let staged = first_given(&[
        ("--staged", args.staged),
        ("--file", !args.files.is_empty()),
        ("--dir", !args.dirs.is_empty()),
        ("--repo", !args.repos.is_empty()),
        ("--ingest", args.do_ingest),
        ("--include-drafts", args.include_drafts),
        ("--outbox", args.outbox.is_some()),
    ]);
    let path = args.path.as_deref();
    if let Some(staged) = staged {
        if let Some(other) = pages.or(typed).or(path.map(|_| "PATH")) {
            return Err(two_forms(other, staged));
        }
        return if args.staged {
            Ok(Form::Staged)
        } else {
            Err(format!(
                "{staged} needs --staged; see `cairn knowledge import --help`"
            ))
        };
    }
    if let (Some(pages), Some(typed)) = (pages, typed) {
        return Err(two_forms(pages, typed));
    }
    let Some(path) = path else {
        return Err("Missing argument 'PATH'.".to_string());
    };
    Ok(match typed {
        Some(_) => Form::Typed(path),
        None => Form::Pages(path),
    })
}

fn first_given(options: &[(&'static str, bool)]) -> Option<&'static str> {
    options
        .iter()
        .find(|(_, given)| *given)
        .map(|(name, _)| *name)
}

fn two_forms(one: &str, other: &str) -> String {
    format!(
        "{one} does not work with {other}: they belong to two forms of import; see \
         `cairn knowledge import --help`"
    )
}

pub(super) fn knowledge_import(args: &ImportArgs) -> ExitCode {
    match import_form(args) {
        Ok(Form::Pages(path)) => import_as_pages(path, args),
        Ok(Form::Typed(path)) => import_typed(path, args),
        Ok(Form::Staged) => knowledge_ingest(
            &args.files,
            &args.dirs,
            &args.repos,
            args.do_ingest,
            args.include_drafts,
            args.outbox.as_deref(),
            args.db.as_deref(),
            args.knowledge.as_deref(),
        ),
        Err(why) => usage_error(USAGE, &why),
    }
}

/// The bundle a command writes to; without `--knowledge` its folder is made first.
pub(super) fn writable_bundle(
    knowledge: Option<&str>,
    db: Option<&str>,
) -> Result<Bundle, ExitCode> {
    match knowledge {
        Some(_) => Ok(knowledge_bundle(knowledge, db)),
        None => ensure_knowledge(db),
    }
}

fn import_as_pages(path: &str, args: &ImportArgs) -> ExitCode {
    let request = import_request(
        path,
        args.dry_run,
        args.no_redact,
        args.db.as_deref(),
        args.knowledge.as_deref(),
    );
    let bundle = Bundle::new(&request.knowledge);
    let existing = stored_documents(&bundle, &request.path);
    let mut written = BTreeSet::new();
    let code = import_pages(&request, &existing, &mut |outcome| {
        if matches!(outcome.kind, OutcomeKind::Created | OutcomeKind::Updated)
            && let Some(id) = &outcome.page_id
        {
            written.insert(id.clone());
        }
    });
    if !request.dry_run {
        embed_rewritten(&request.db, &bundle, &written);
        update_links(&request.db, &bundle, &written);
    }
    code
}

/// Per file of a plain import: the knowledge document it updates, or why it is left out.
fn stored_documents(bundle: &Bundle, root: &Path) -> HashMap<PathBuf, Result<String, String>> {
    let spec_ids = bundle.list_concepts(Some("knowledge/spec/"));
    if spec_ids.is_empty() {
        return HashMap::new();
    }
    let spec_titles = LazyCell::new(|| {
        spec_ids
            .iter()
            .filter_map(|id| bundle.read_concept(id).ok()?.title)
            .collect::<HashSet<_>>()
    });
    let (mut md_files, complete) = walk_md(root, LINKED_ENTRY_LIMIT);
    md_files.sort();
    // A file behind a link is not opened, so whether the typed import gave it a slug is unknown.
    let mut surely_taken = HashSet::new();
    let mut maybe_taken = HashSet::new();
    let mut found = HashMap::new();
    for (path, linked) in md_files {
        if !linked && read_import_file(&path).is_err() {
            continue;
        }
        let (title, slug) = title_and_slug(&path, &mut surely_taken);
        let (_, latest_slug) = title_and_slug(&path, &mut maybe_taken);
        let certain = complete && slug == latest_slug;
        maybe_taken.insert(latest_slug);
        if linked {
            continue;
        }
        let title = tools_km::strip_private_data(&title);
        if certain {
            let id = tools_km::resolve_doc_concept_id(bundle, &title, "spec", Some(&slug))
                .ok()
                .filter(|id| matches!(tools_km::get_document(bundle, id), Ok(Some(_))));
            surely_taken.insert(slug);
            if let Some(id) = id {
                found.insert(path, Ok(id));
            }
        } else if spec_titles.contains(&title) {
            found.insert(path, Err(UNSURE_DOCUMENT.to_string()));
        }
    }
    found
}

struct Rewritten<'a> {
    stored: BundleConcepts<'a>,
    ids: Vec<String>,
}

impl ConceptSource for Rewritten<'_> {
    fn list(&self, _prefix: &str) -> Vec<String> {
        self.ids.clone()
    }

    fn read(&self, concept_id: &str) -> Option<ConceptText> {
        self.stored.read(concept_id)
    }

    fn exists(&self, concept_id: &str) -> Option<bool> {
        self.stored.exists(concept_id)
    }
}

/// The importer drops the vectors of a knowledge document it rewrites.
fn embed_rewritten(db: &Path, bundle: &Bundle, written: &BTreeSet<String>) {
    let ids: Vec<String> = written
        .iter()
        .filter(|id| id.starts_with(KNOWLEDGE_PREFIX))
        .cloned()
        .collect();
    if ids.is_empty() || tools_search::semantic_env().backend == EffectiveBackend::Unavailable {
        return;
    }
    let rewritten = Rewritten {
        stored: BundleConcepts(bundle),
        ids,
    };
    let embedded = open_db_writable(db)
        .map_err(|e| e.to_string())
        .and_then(|conn| embed_knowledge(&conn, &rewritten, 32, |_, _| {}));
    if let Err(why) = embedded {
        ui::warning(&format!(
            "the updated documents are stored without embeddings: {why}. \
             `cairn knowledge embed` creates them."
        ));
    }
}

fn update_links(db: &Path, bundle: &Bundle, written: &BTreeSet<String>) {
    let workspace = conn_store_workspace(&db.to_string_lossy());
    let workspace = Path::new(&workspace);
    link_update::after(Event::EntrySaved, db, &bundle.root, workspace);
    if let Some(line) = links_line(db, bundle, workspace, written) {
        say(&line, 0);
    }
}

/// What the written documents link to, as `knowledge related` shows it for each of them.
fn links_line(
    db: &Path,
    bundle: &Bundle,
    workspace: &Path,
    written: &BTreeSet<String>,
) -> Option<String> {
    if written.is_empty() {
        return None;
    }
    let conn = open_db_read_only(db).ok()?;
    let missed = compute(&conn, bundle, workspace)
        .ok()?
        .unlinked
        .iter()
        .filter(|unlinked| written.contains(&unlinked.entry))
        .count();
    let (mut entries, mut code) = (0, 0);
    for id in written {
        for neighbour in neighbours(&conn, bundle, id).ok()? {
            if neighbour.direction == "incoming" {
                continue;
            }
            match neighbour.linked {
                Linked::Entry { .. } => entries += 1,
                Linked::Code(_) => code += 1,
            }
        }
    }
    if entries + code + missed == 0 {
        return None;
    }
    let noun = ui::plural(entries, "entry", "entries");
    let mut line = format!("Links: {entries} to {noun}, {code} to code");
    if missed > 0 {
        let names = ui::plural(missed, "name", "names");
        line.push_str(&format!(
            "; {missed} {names} made no link, see `cairn knowledge related ENTRY`"
        ));
    }
    line.push('.');
    Some(line)
}

/// An import pass's outcome: ids stored, files not read, and writes that failed.
#[derive(Default)]
struct TypedReport {
    imported: Vec<String>,
    skipped: Vec<(PathBuf, String)>,
    failed: Vec<(PathBuf, String)>,
}

fn import_typed(dir_path: &str, args: &ImportArgs) -> ExitCode {
    let root = PathBuf::from(dir_path);
    if !root.is_dir() {
        let why = if root.exists() {
            "--type, --tags and --affects need a folder of markdown files, not a file"
        } else {
            "Import directory does not exist"
        };
        return cli_err(&format!("{why}: {dir_path}"));
    }
    let bundle = match writable_bundle(args.knowledge.as_deref(), args.db.as_deref()) {
        Ok(bundle) => bundle,
        Err(code) => return code,
    };
    let doc_type = args.doc_type.as_deref().unwrap_or("spec");
    let tags = tools_km::split_csv(args.tags.as_deref().unwrap_or_default());
    let affects = tools_km::split_csv(args.affects.as_deref().unwrap_or_default());
    let mut report = TypedReport::default();
    let (mut md_files, _) = walk_md(&root, usize::MAX);
    md_files.sort();
    let mut seen_slugs = HashSet::new();
    for (md_file, _) in md_files {
        let text = match read_import_file(&md_file) {
            Ok(text) => text,
            Err(reason) => {
                report.skipped.push((md_file, reason));
                continue;
            }
        };
        let (title, slug) = title_and_slug(&md_file, &mut seen_slugs);
        seen_slugs.insert(slug.clone());
        match tools_km::add_document_with_slug(
            &bundle,
            &title,
            &text,
            doc_type,
            tags.clone(),
            Vec::new(),
            affects.clone(),
            None,
            None,
            None,
            None,
            None,
            "imported",
            Some(&slug),
            None,
            None,
        ) {
            Ok(cid) => report.imported.push(cid),
            Err(e) => report.failed.push((md_file, e.0)),
        }
    }
    let imported = report.imported.len();
    let noun = ui::plural(imported, "document", "documents");
    say(&format!("Imported {imported} {noun}."), 0);
    for cid in &report.imported {
        println!("  {cid}");
    }
    if !report.skipped.is_empty() {
        ui::warning(&format!("{} skipped:", report.skipped.len()));
        list_left_out(&report.skipped);
    }
    if !report.failed.is_empty() {
        ui::error(&format!("{} failed:", report.failed.len()));
        list_left_out(&report.failed);
    }
    if report.failed.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn list_left_out(files: &[(PathBuf, String)]) {
    for (path, reason) in files {
        eprintln!("  {}: {reason}", path.display());
    }
}

/// A file's document title, and the slug the typed import gives it after those in `taken`.
fn title_and_slug(md_file: &Path, taken: &mut HashSet<String>) -> (String, String) {
    let stem = md_file
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let title = tools_km::title_case(&stem.replace(['-', '_'], " "));
    let slug = unique_slug(&tools_km::slugify(&title), &dir_name(md_file), taken);
    (title, slug)
}

/// The document text, or why the file is not importable.
fn read_import_file(md_file: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(md_file).map_err(|e| {
        format!(
            "unreadable: {}",
            os_error_text(&e, &md_file.display().to_string())
        )
    })?;
    // Reading a pipe or a device may never end.
    if !meta.is_file() {
        return Err("not a regular file".to_string());
    }
    if meta.len() > IMPORT_MAX_FILE_SIZE {
        return Err(format!(
            "exceeds the {} MiB import limit",
            IMPORT_MAX_FILE_SIZE / (1024 * 1024)
        ));
    }
    std::fs::read_to_string(md_file).map_err(|e| {
        format!(
            "not readable as text: {}",
            os_error_text(&e, &md_file.display().to_string())
        )
    })
}

/// The markdown files below a folder, each marked when a link leads to it; the flag is false
/// when there are more than `linked_left` entries behind links and the list stops short.
fn walk_md(root: &Path, mut linked_left: usize) -> (Vec<(PathBuf, bool)>, bool) {
    let mut out = Vec::new();
    let mut complete = true;
    let mut stack = vec![(root.to_path_buf(), false)];
    while let Some((dir, under_link)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let linked = under_link || entry.file_type().is_ok_and(|t| t.is_symlink());
            if linked {
                if linked_left == 0 {
                    complete = false;
                    if under_link {
                        break;
                    }
                    continue;
                }
                linked_left -= 1;
            }
            let p = entry.path();
            if p.is_dir() {
                stack.push((p, linked));
            } else if p.extension().is_some_and(|e| e == "md") {
                out.push((p, linked));
            }
        }
    }
    (out, complete)
}

fn dir_name(path: &Path) -> String {
    path.parent()
        .map(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default()
        })
        .unwrap_or_default()
}
