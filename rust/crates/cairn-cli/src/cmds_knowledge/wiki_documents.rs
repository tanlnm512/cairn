//! Imported document pages: the page import's report, `show` and `remove`.

use std::collections::HashMap;
use std::process::ExitCode;

use super::docs::say;
use super::helpers::{cli_err, knowledge_bundle, knowledge_path_arg, open_db_writable};
use crate::cli_paths::db_path;
use crate::ui;
use cairn_query::tools_documents::import::{self, FileOutcome, ImportRequest, OutcomeKind};
use cairn_query::tools_documents::read::{ReadError, contents_block, read_document};
use std::path::PathBuf;

/// The typed import stores knowledge documents; every other import outcome is a page.
fn is_knowledge_document(outcome: &FileOutcome) -> bool {
    let id = outcome.page_id.as_deref();
    id.is_some_and(|id| id.starts_with("knowledge/"))
}

/// One outcome line: the outcome word, the file and a detail, separated by at
/// least two spaces (FR-003, FR-004).
fn outcome_line(outcome: &FileOutcome, dry_run: bool) -> String {
    let word = match outcome.kind {
        OutcomeKind::Created if dry_run => "would create",
        OutcomeKind::Updated if dry_run => "would update",
        OutcomeKind::Unchanged if dry_run => "would leave unchanged",
        OutcomeKind::Skipped | OutcomeKind::Failed if dry_run => "would skip",
        OutcomeKind::Created => "created",
        OutcomeKind::Updated => "updated",
        OutcomeKind::Unchanged => "unchanged",
        OutcomeKind::Skipped => "skipped",
        OutcomeKind::Failed => "failed",
    };
    let page = outcome.page_id.as_deref().unwrap_or_default();
    let document = is_knowledge_document(outcome);
    let noun = if document { "document" } else { "page" };
    let redacted = match outcome.redactions {
        0 => String::new(),
        count => format!(", {count} redacted"),
    };
    let detail = match outcome.kind {
        OutcomeKind::Created | OutcomeKind::Updated if document => {
            format!("document {page}{redacted}")
        }
        OutcomeKind::Created | OutcomeKind::Updated => {
            let mut detail = format!("page {page}");
            if outcome.as_written {
                detail.push_str(", as written");
            }
            detail.push_str(&format!(", {}", passages(outcome.passages)));
            if outcome.not_indexed > 0 {
                detail.push_str(&format!(", {} not indexed", outcome.not_indexed));
            }
            detail.push_str(&format!(", {} embedded", outcome.embedded));
            detail.push_str(&redacted);
            detail
        }
        OutcomeKind::Unchanged => {
            let mut detail = format!("{noun} {page}");
            if outcome.embedded > 0 {
                detail.push_str(&format!(", {} embedded", passages(outcome.embedded)));
            }
            if let Some(now_at) = &outcome.now_at {
                detail.push_str(&format!(", now at {now_at}"));
            }
            detail
        }
        OutcomeKind::Skipped => outcome.reason.clone().unwrap_or_default(),
        OutcomeKind::Failed => format!(
            "{noun} {page}, {}",
            outcome.reason.as_deref().unwrap_or_default()
        ),
    };
    format!("{word}  {}  {detail}", outcome.file)
}

fn passages(count: usize) -> String {
    format!("{count} {}", ui::plural(count, "passage", "passages"))
}

fn documents_text(count: usize) -> String {
    format!("{count} {}", ui::plural(count, "document", "documents"))
}

fn redacted_items(count: usize) -> String {
    let items = ui::plural(
        count,
        "private block or credential-shaped string",
        "private blocks and credential-shaped strings",
    );
    format!("{count} {items}")
}

pub(super) fn import_request(
    path: &str,
    dry_run: bool,
    no_redact: bool,
    db: Option<&str>,
    knowledge: Option<&str>,
) -> ImportRequest {
    ImportRequest {
        path: PathBuf::from(path),
        db: db_path(db),
        knowledge: knowledge_path_arg(knowledge, db),
        redact: !no_redact,
        dry_run,
    }
}

/// One outcome line per file as it is handled, then the closing count,
/// redaction and embedding lines (FR-001, FR-003, FR-004, FR-023).
pub(super) fn import_pages(
    request: &ImportRequest,
    existing: &HashMap<PathBuf, Result<String, String>>,
    handled: &mut dyn FnMut(&FileOutcome),
) -> ExitCode {
    let dry_run = request.dry_run;
    let mut documents = KnowledgeDocuments::default();
    let report = match import::import_documents_over(request, existing, &mut |outcome| {
        println!("{}", outcome_line(&outcome, dry_run));
        documents.count(&outcome);
        handled(&outcome);
    }) {
        Ok(report) => report,
        Err(error) => return cli_err(&error.to_string()),
    };
    // A knowledge document is redacted even with --no-redact, so it gets no advice to use it.
    let page_redactions = report.redactions - documents.redactions;
    let redacted_pages = report.redacted_documents - documents.redacted;
    let total = report.created + report.updated + report.unchanged + report.skipped + report.failed;
    if dry_run {
        say(
            &format!(
                "Dry-run: {} would be imported: {} created, {} updated, \
                 {} unchanged, {} skipped; nothing was written.",
                documents_text(total),
                report.created,
                report.updated,
                report.unchanged,
                report.skipped
            ),
            0,
        );
        if page_redactions > 0 {
            say(
                &format!(
                    "Would redact {} in {} -- import with --no-redact to store a document \
                     as written.",
                    redacted_items(page_redactions),
                    documents_text(redacted_pages)
                ),
                0,
            );
        }
        if documents.redactions > 0 {
            say(
                &format!(
                    "Would redact {} in {} knowledge {}.",
                    redacted_items(documents.redactions),
                    documents.redacted,
                    ui::plural(documents.redacted, "document", "documents")
                ),
                0,
            );
        }
        if !report.backend_available {
            ui::warning(
                "no embedding backend is available; passages would be stored \
                 without embeddings.",
            );
        }
        return ExitCode::SUCCESS;
    }
    say(
        &format!(
            "Imported {}: {} created, {} updated, {} unchanged, {} skipped, {} failed.",
            documents_text(total),
            report.created,
            report.updated,
            report.unchanged,
            report.skipped,
            report.failed
        ),
        0,
    );
    if page_redactions > 0 {
        say(
            &format!(
                "Redacted {} in {} -- import again with --no-redact to store a document \
                 as written.",
                redacted_items(page_redactions),
                documents_text(redacted_pages)
            ),
            0,
        );
    }
    if documents.redactions > 0 {
        say(
            &format!(
                "Redacted {} in {} knowledge {}.",
                redacted_items(documents.redactions),
                documents.redacted,
                ui::plural(documents.redacted, "document", "documents")
            ),
            0,
        );
    }
    if report.awaiting > 0 {
        say(
            &format!(
                "Embedded {}; {} awaiting embedding -- run `cairn knowledge import PATH` \
                 again once an embedding backend is available.",
                passages(report.embedded),
                report.awaiting
            ),
            0,
        );
    } else if documents.handled == 0
        || documents.handled < report.created + report.updated + report.unchanged
    {
        say(&format!("Embedded {}.", passages(report.embedded)), 0);
    }
    if !report.backend_available {
        ui::warning(
            "no embedding backend is available; passages are stored without \
             embeddings.",
        );
    }
    ExitCode::SUCCESS
}

/// The part of an import's counts that belongs to knowledge documents.
#[derive(Default)]
struct KnowledgeDocuments {
    handled: usize,
    redacted: usize,
    redactions: usize,
}

impl KnowledgeDocuments {
    fn count(&mut self, outcome: &FileOutcome) {
        if !is_knowledge_document(outcome) || outcome.kind == OutcomeKind::Failed {
            return;
        }
        self.handled += 1;
        self.redactions += outcome.redactions;
        self.redacted += usize::from(outcome.redactions > 0);
    }
}

/// The as-written line a page imported with `--no-redact` prints after its
/// source line, on every surface that presents the page (FR-032).
fn as_written_line() -> &'static str {
    "Imported as written (--no-redact): private blocks and credential-shaped strings are not redacted."
}

/// `cairn knowledge show PAGE-ID`: title, source, the as-written line where it
/// applies, the contents and the document text (FR-026).
pub(super) fn wiki_show(page_id: &str, db: Option<&str>, knowledge: Option<&str>) -> ExitCode {
    let bundle = knowledge_bundle(knowledge, db);
    let page = match read_document(&bundle, page_id) {
        Ok(page) => page,
        Err(ReadError::Unreadable(reason)) => {
            return cli_err(&format!("the page file could not be read: {reason}"));
        }
        Err(_) => return cli_err(&format!("no document page with id '{page_id}'.")),
    };
    println!("{}", ui::heading(&page.title));
    println!("Source: {}", page.source);
    if page.as_written {
        println!("{}", as_written_line());
    }
    println!();
    let contents = contents_block(&page.toc);
    if !contents.is_empty() {
        println!("{contents}");
        println!();
    }
    print_text(&page.text);
    ExitCode::SUCCESS
}

pub(super) fn print_text(text: &str) {
    if text.ends_with('\n') {
        print!("{text}");
    } else {
        println!("{text}");
    }
}

/// `cairn knowledge remove PAGE-ID`: the page's vectors, then its file, confirmed on
/// one line; an unknown id removes nothing and needs no store (FR-007).
pub(super) fn wiki_remove(page_id: &str, db: Option<&str>, knowledge: Option<&str>) -> ExitCode {
    let bundle = knowledge_bundle(knowledge, db);
    if read_document(&bundle, page_id).is_err() {
        return cli_err(&format!("no document page with id '{page_id}'."));
    }
    let conn = match open_db_writable(&db_path(db)) {
        Ok(conn) => conn,
        Err(e) => return cli_err(&format!("cannot write the store: {e}")),
    };
    match import::remove_document(&conn, &bundle, page_id) {
        Ok(removed) => {
            let removal = format!(
                "Removed document page '{}' and its {}.",
                removed.page_id,
                passages(removed.passages)
            );
            say(&removal, 0);
            ExitCode::SUCCESS
        }
        Err(e) => cli_err(&e.0),
    }
}
