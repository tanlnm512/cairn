//! Imported document pages in the dashboard (FR-015, FR-017 to FR-019):
//! the wiki catalog's Documents context and the `/documents/{*page}` reading view.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use axum::extract::{Path as AxumPath, State};
use axum::http::{StatusCode, Uri};
use axum::response::Response;
use serde_json::{Value, json};

use cairn_query::tools_documents::excerpt;
use cairn_query::tools_documents::read::{DocumentPage, ReadError, read_document};
use cairn_query::tools_documents::search::search_passages;
use cairn_query::tools_documents::split::split_passages;
use cairn_query::tools_km::{Bundle, DOCUMENT_PAGES_PREFIX};

use super::data::{self, StoreOpenError};
use super::kb;
use super::markdown::{
    PassageMark, fragment_anchor, html_escape, html_unescape, inline_link_targets, render_document,
    site_path,
};
use super::{AppState, Params, not_found_page, resolve_selection, selection_missing_response};

/// The generated-wiki unreadable state; the catalog renders it alone.
pub(super) fn wiki_unreadable(
    state: &AppState,
    uri: &Uri,
    error: &str,
    store_key: &str,
) -> Response {
    state.render(
        uri.path(),
        "wiki_unreadable.html",
        json!({"manifest_error": error, "store_key": store_key}),
        store_key,
        StatusCode::OK,
    )
}

const AWAITING_NOTE_PREFIX: &str = "Keyword matches only — ";
const UNAVAILABLE_BACKEND_NOTE: &str =
    "Keyword matches only — the embedding backend is unavailable.";
const SEARCH_LIMIT: usize = 10;
const SEARCH_THRESHOLD: f64 = 0.3;
const MIN_QUERY_CHARS: usize = 2;

/// The stored extension as its contracted label (ux.md format labels),
/// matching the daemon's `wiki_read` rendering.
fn format_label(format: &str) -> &str {
    match format {
        "md" | "markdown" => "Markdown",
        "pdf" => "PDF",
        "docx" => "Word",
        other => other,
    }
}

/// The Documents context of `/wiki` (FR-015): the imported-document table, up
/// to ten passages from a query of two characters or more; hidden while a
/// repo or state filter narrows the pages, reading page files only (D-009).
pub(super) fn catalog_context(
    knowledge: &str,
    db: Option<&str>,
    query: &str,
    repo: &str,
    state_filter: &str,
) -> Value {
    let bundle = Bundle::new(knowledge);
    let documents = document_rows(&bundle);
    let narrowed = !repo.is_empty() || kb::DERIVED_STATES.contains(&state_filter);
    let searched = query.chars().count() >= MIN_QUERY_CHARS;
    let mut context = json!({
        "count": documents.len(),
        "documents": documents,
        "visible": searched || !narrowed,
        "searched": searched,
    });
    if searched {
        let (passages, note, unavailable) = passage_results(&bundle, db, query);
        context["passages"] = passages;
        context["note"] = Value::from(note);
        context["unavailable"] = Value::from(unavailable);
    }
    context
}

fn document_rows(bundle: &Bundle) -> Vec<Value> {
    let mut rows: Vec<Value> = Vec::new();
    for cid in bundle.list_concepts(Some(DOCUMENT_PAGES_PREFIX)) {
        let Ok(concept) = bundle.read_concept(&cid) else {
            continue;
        };
        let title = concept.title.clone().unwrap_or_else(|| cid.clone());
        let split = split_passages(&concept.body);
        let first_text = split
            .passages
            .first()
            .map(|passage| excerpt(&passage.text))
            .unwrap_or_default();
        rows.push(json!({
            "title": title,
            "tail": cid.strip_prefix(DOCUMENT_PAGES_PREFIX).unwrap_or(&cid),
            "source": concept
                .ext_str("doc_rel")
                .unwrap_or_else(|| concept.ext_str("doc_source").unwrap_or_default()),
            "format": format_label(concept.ext_str("doc_format").unwrap_or("markdown")),
            "excerpt": first_text,
        }));
    }
    rows.sort_by(|a, b| {
        let title = |row: &Value| row["title"].as_str().unwrap_or("").to_string();
        let id = |row: &Value| row["tail"].as_str().unwrap_or("").to_string();
        title(a).cmp(&title(b)).then_with(|| id(a).cmp(&id(b)))
    });
    rows
}

/// The passage results of one catalog query, or the sentence that says why
/// there are none: a missing or unreadable store makes document search
/// unavailable and the generated-page results still show (D-009).
fn passage_results(bundle: &Bundle, db: Option<&str>, query: &str) -> (Value, String, String) {
    let conn = match data::open_store(db) {
        Ok(conn) => conn,
        Err(err) => return (json!([]), String::new(), unavailable_sentence(&err)),
    };
    let outcome = match search_passages(&conn, bundle, query, SEARCH_LIMIT, SEARCH_THRESHOLD) {
        Ok(outcome) => outcome,
        Err(err) => {
            return (
                json!([]),
                String::new(),
                format!(
                    "Document search is unavailable: the store database could not be read ({err})."
                ),
            );
        }
    };
    let passages: Vec<Value> = outcome
        .hits
        .iter()
        .map(|hit| {
            let title = bundle
                .read_concept(&hit.doc_id)
                .ok()
                .and_then(|concept| concept.title)
                .unwrap_or_else(|| hit.doc_id.clone());
            let label = if hit.heading_path.is_empty() {
                format!("{title} > (start of document)")
            } else {
                format!("{title} > {}", hit.heading_path)
            };
            let tail = hit
                .doc_id
                .strip_prefix(DOCUMENT_PAGES_PREFIX)
                .unwrap_or(&hit.doc_id);
            json!({
                "label": label,
                "tail": tail,
                "index": hit.passage_index,
                "excerpt": excerpt(&hit.text),
                "page_id": hit.doc_id,
                "provenance": hit.provenance,
            })
        })
        .collect();
    let note = if !outcome.backend_available {
        UNAVAILABLE_BACKEND_NOTE.to_string()
    } else if outcome.awaiting > 0 {
        format!(
            "{AWAITING_NOTE_PREFIX}{} of {} passages are not embedded. Run \
             `cairn wiki import PATH` again with an embedding backend available to search by \
             meaning.",
            outcome.awaiting, outcome.passages_total
        )
    } else {
        String::new()
    };
    (json!(passages), note, String::new())
}

fn unavailable_sentence(err: &StoreOpenError) -> String {
    match err {
        StoreOpenError::Missing(_) => "Document search is unavailable: this workspace has no \
             store database yet. Import documents with `cairn wiki import PATH`."
            .to_string(),
        StoreOpenError::Unreadable { reason, .. } => {
            format!(
                "Document search is unavailable: the store database could not be read ({reason})."
            )
        }
    }
}

/// The reading view at `/documents/{*page}` (FR-017); `?passage=N` marks one
/// passage (FR-018). Only read routes exist; a page outside the document area
/// answers not found (NFR-002).
pub(super) async fn document_page(
    State(state): State<AppState>,
    AxumPath(page): AxumPath<String>,
    uri: Uri,
) -> Response {
    let params = Params::parse(uri.query().unwrap_or(""));
    let Ok(selection) = resolve_selection(&state, Some(&params), None) else {
        return selection_missing_response(params.str_or("store").as_str());
    };
    let page_id = format!("{DOCUMENT_PAGES_PREFIX}{page}");
    let bundle = Bundle::new(&selection.knowledge);
    let doc = match read_document(&bundle, &page_id) {
        Ok(doc) => doc,
        Err(ReadError::Unreadable(reason)) => return unreadable_page(&reason),
        Err(_) => {
            return not_found_page(
                StatusCode::NOT_FOUND,
                "Document not found",
                "No imported document exists at this id. Import the file again with \
                 <code>cairn wiki import PATH</code>.",
                "/wiki",
                "Back to the wiki",
            );
        }
    };
    let mark = params
        .get("passage")
        .and_then(|value| value.parse::<usize>().ok())
        .and_then(|index| {
            split_passages(&doc.text)
                .passages
                .into_iter()
                .find(|passage| passage.index == index)
                .map(|passage| PassageMark {
                    index,
                    start: passage.line_start,
                    end: passage.line_end,
                })
        });
    let doc_links = document_link_map(&bundle, &doc, &selection.store_key);
    let (html, outline) = render_document(&doc.text, &HashMap::new(), &doc_links, mark.as_ref());
    state.render(
        uri.path(),
        "document_page.html",
        json!({
            "page": {
                "page_id": doc.page_id,
                "title": doc.title,
                "source": doc.source,
                "format": format_label(&doc.format),
                "passages": doc.passages,
                "as_written": doc.as_written,
            },
            "html": html,
            "toc": outline,
            "store_key": selection.store_key,
        }),
        &selection.store_key,
        StatusCode::OK,
    )
}

fn unreadable_page(reason: &str) -> Response {
    not_found_page(
        StatusCode::INTERNAL_SERVER_ERROR,
        "This document page cannot be read",
        &format!(
            "The page file could not be read ({}). Import its source file again with \
             <code>cairn wiki import PATH</code>.",
            html_escape(reason, false)
        ),
        "/wiki",
        "Back to the wiki",
    )
}

/// Hrefs for the document's links that name another imported document page
/// (FR-019); the renderer emits them as same-origin links, everything else
/// stays escaped literal text.
fn document_link_map(
    bundle: &Bundle,
    page: &DocumentPage,
    store_key: &str,
) -> HashMap<String, String> {
    let mut sources: HashMap<PathBuf, String> = HashMap::new();
    for cid in bundle.list_concepts(Some(DOCUMENT_PAGES_PREFIX)) {
        if cid == page.page_id {
            continue;
        }
        if let Ok(concept) = bundle.read_concept(&cid)
            && let Some(source) = concept.ext_str("doc_source")
        {
            sources.insert(PathBuf::from(source), cid);
        }
    }
    if sources.is_empty() {
        return HashMap::new();
    }
    let base = Path::new(&page.source)
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let mut map = HashMap::new();
    for target in inline_link_targets(&page.text) {
        // The harvest runs over escaped text; paths resolve on the real name.
        let target = html_unescape(&target);
        if target.starts_with("http://")
            || target.starts_with("https://")
            || target.starts_with('#')
            || site_path(&target)
        {
            continue;
        }
        let Some(href) = resolve_doc_link(&base, &target, &sources, bundle, store_key) else {
            continue;
        };
        // The renderer parses escaped text, so the key is the escaped target.
        map.insert(html_escape(&target, false), href);
    }
    map
}

fn resolve_doc_link(
    base: &Path,
    target: &str,
    sources: &HashMap<PathBuf, String>,
    bundle: &Bundle,
    store_key: &str,
) -> Option<String> {
    let (path_part, fragment) = match target.split_once('#') {
        Some((path, fragment)) => (path, Some(fragment)),
        None => (target, None),
    };
    if path_part.is_empty() {
        return None;
    }
    let joined = base.join(path_part);
    let cid = sources
        .get(&joined)
        .cloned()
        .or_else(|| canonical_match(&joined, sources))?;
    let tail = cid.strip_prefix(DOCUMENT_PAGES_PREFIX).unwrap_or(&cid);
    let mut href = format!("/documents/{tail}");
    if !store_key.is_empty() {
        href.push_str("?store=");
        href.push_str(&super::shell::urlencode(store_key));
    }
    if let Some(fragment) = fragment
        && let Ok(other) = read_document(bundle, &cid)
        && let Some(anchor) = fragment_anchor(&other.text, fragment)
    {
        href.push('#');
        href.push_str(&anchor);
    }
    Some(href)
}

fn canonical_match(joined: &Path, sources: &HashMap<PathBuf, String>) -> Option<String> {
    let resolved = joined.canonicalize().ok()?;
    sources
        .iter()
        .find(|(source, _)| {
            source
                .canonicalize()
                .map(|canonical| canonical == resolved)
                .unwrap_or(false)
        })
        .map(|(_, cid)| cid.clone())
}
