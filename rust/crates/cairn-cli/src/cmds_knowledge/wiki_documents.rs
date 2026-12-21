//! `cairn wiki` document-page commands: import, show, remove, and the
//! document part of status.

use std::process::ExitCode;

use super::helpers::{
    cli_err, knowledge_path_arg, open_db_read_only, open_db_writable, resolve_bundle,
};
use crate::cli_paths::db_path;
use cairn_query::tools_documents::import::{self, FileOutcome, ImportRequest, OutcomeKind};
use cairn_query::tools_documents::read::{ReadError, contents_block, read_document};
use cairn_query::tools_km::Bundle;
use std::path::PathBuf;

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
    let detail = match outcome.kind {
        OutcomeKind::Created | OutcomeKind::Updated => {
            let mut detail = format!("page {page}");
            if outcome.as_written {
                detail.push_str(", as written");
            }
            detail.push_str(&format!(", {} passage(s)", outcome.passages));
            if outcome.not_indexed > 0 {
                detail.push_str(&format!(", {} not indexed", outcome.not_indexed));
            }
            detail.push_str(&format!(", {} embedded", outcome.embedded));
            if outcome.redactions > 0 {
                detail.push_str(&format!(", {} redacted", outcome.redactions));
            }
            detail
        }
        OutcomeKind::Unchanged => {
            let mut detail = format!("page {page}");
            if outcome.embedded > 0 {
                detail.push_str(&format!(", {} passage(s) embedded", outcome.embedded));
            }
            if let Some(now_at) = &outcome.now_at {
                detail.push_str(&format!(", now at {now_at}"));
            }
            detail
        }
        OutcomeKind::Skipped => outcome.reason.clone().unwrap_or_default(),
        OutcomeKind::Failed => format!(
            "page {}, {}",
            page,
            outcome.reason.as_deref().unwrap_or_default()
        ),
    };
    format!("{word}  {}  {detail}", outcome.file)
}

/// `cairn wiki import PATH`: one outcome line per file as it is handled, then
/// the closing count, redaction and embedding lines (FR-001, FR-003, FR-004,
/// FR-023).
pub(super) fn wiki_import(
    path: &str,
    dry_run: bool,
    no_redact: bool,
    db: Option<&str>,
    knowledge: Option<&str>,
) -> ExitCode {
    let request = ImportRequest {
        path: PathBuf::from(path),
        db: db_path(db),
        knowledge: knowledge_path_arg(knowledge),
        redact: !no_redact,
        dry_run,
    };
    let report = match import::import_documents(&request, &mut |outcome| {
        println!("{}", outcome_line(&outcome, dry_run));
    }) {
        Ok(report) => report,
        Err(error) => return cli_err(&error.to_string()),
    };
    let total = report.created + report.updated + report.unchanged + report.skipped + report.failed;
    if dry_run {
        println!(
            "Dry-run: {total} document(s) would be imported: {} created, {} updated, \
             {} unchanged, {} skipped; nothing was written.",
            report.created, report.updated, report.unchanged, report.skipped
        );
        if report.redactions > 0 {
            println!(
                "Would redact {} private block(s) and credential-shaped string(s) in {} \
                 document(s) -- import with --no-redact to store a document as written.",
                report.redactions, report.redacted_documents
            );
        }
        if !report.backend_available {
            eprintln!(
                "Warning: no embedding backend is available; passages would be stored \
                 without embeddings."
            );
        }
        return ExitCode::SUCCESS;
    }
    println!(
        "Imported {total} document(s): {} created, {} updated, {} unchanged, {} skipped, \
         {} failed.",
        report.created, report.updated, report.unchanged, report.skipped, report.failed
    );
    if report.redactions > 0 {
        println!(
            "Redacted {} private block(s) and credential-shaped string(s) in {} document(s) \
             -- import again with --no-redact to store a document as written.",
            report.redactions, report.redacted_documents
        );
    }
    if report.awaiting > 0 {
        println!(
            "Embedded {} passage(s); {} awaiting embedding -- run `cairn wiki import PATH` \
             again once an embedding backend is available.",
            report.embedded, report.awaiting
        );
    } else {
        println!("Embedded {} passage(s).", report.embedded);
    }
    if !report.backend_available {
        eprintln!(
            "Warning: no embedding backend is available; passages are stored without \
             embeddings."
        );
    }
    ExitCode::SUCCESS
}

/// The as-written line a page imported with `--no-redact` prints after its
/// source line, on every surface that presents the page (FR-032).
fn as_written_line() -> &'static str {
    "Imported as written (--no-redact): private blocks and credential-shaped strings are not redacted."
}

/// `cairn wiki show PAGE-ID`: title, source, the as-written line where it
/// applies, the contents and the document text (FR-026).
pub(super) fn wiki_show(page_id: &str, knowledge: Option<&str>) -> ExitCode {
    let bundle = resolve_bundle(&knowledge_path_arg(knowledge));
    let page = match read_document(&bundle, page_id) {
        Ok(page) => page,
        Err(ReadError::Unreadable(reason)) => {
            return cli_err(&format!("the page file could not be read: {reason}"));
        }
        Err(_) => return cli_err(&format!("no document page with id '{page_id}'.")),
    };
    println!("{}", page.title);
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
    if page.text.ends_with('\n') {
        print!("{}", page.text);
    } else {
        println!("{}", page.text);
    }
    ExitCode::SUCCESS
}

/// `cairn wiki remove PAGE-ID`: the page's vectors, then its file, confirmed on
/// one line; an unknown id removes nothing and needs no store (FR-007).
pub(super) fn wiki_remove(page_id: &str, db: Option<&str>, knowledge: Option<&str>) -> ExitCode {
    let bundle = resolve_bundle(&knowledge_path_arg(knowledge));
    if read_document(&bundle, page_id).is_err() {
        return cli_err(&format!("no document page with id '{page_id}'."));
    }
    let conn = match open_db_writable(&db_path(db)) {
        Ok(conn) => conn,
        Err(e) => return cli_err(&format!("cannot write the store: {e}")),
    };
    match import::remove_document(&conn, &bundle, page_id) {
        Ok(removed) => {
            println!(
                "Removed document page '{}' and its {} passage(s).",
                removed.page_id, removed.passages
            );
            ExitCode::SUCCESS
        }
        Err(e) => cli_err(&e.0),
    }
}

/// The document line of `cairn wiki status`, printed after the existing report
/// whenever a document page and a readable store exist (FR-020).
pub(super) fn document_status_line(bundle: &Bundle) -> Option<String> {
    let conn = open_db_read_only(&db_path(None)).ok()?;
    let status = import::document_status(&conn, bundle).ok()?;
    (status.pages > 0).then(|| {
        format!(
            "Document pages: {}  passages={}  awaiting-embedding={}  imported-as-written={}",
            status.pages, status.passages, status.awaiting, status.as_written
        )
    })
}
