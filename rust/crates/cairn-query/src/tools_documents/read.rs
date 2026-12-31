//! Reading a document page: the stored page, its contents block, sections and the read cut.

use yaml_rust2::Yaml;

use crate::tools_documents::READ_MAX_CHARS;
use crate::tools_documents::id_stays_in_document_area;
use crate::tools_documents::split::split_passages;
use crate::tools_km::{Bundle, DOCUMENT_PAGES_PREFIX, ys};

/// Why a page cannot be answered; surfaces render their own wording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadError {
    NotFound(String),
    NothingImported,
    Unreadable(String),
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadError::NotFound(id) => write!(f, "no document page with id '{id}'"),
            ReadError::NothingImported => write!(f, "no document pages are imported"),
            ReadError::Unreadable(reason) => write!(f, "the page file could not be read: {reason}"),
        }
    }
}

/// One heading of the stored table of contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentsEntry {
    pub level: u8,
    pub text: String,
}

/// One document page as stored.
pub struct DocumentPage {
    pub page_id: String,
    pub title: String,
    pub source: String,
    pub rel: Option<String>,
    pub format: String,
    /// True when the page was imported with `--no-redact`.
    pub as_written: bool,
    pub passages: usize,
    pub toc: Vec<ContentsEntry>,
    pub text: String,
}

/// Read one document page of the bundle.
pub fn read_document(bundle: &Bundle, page_id: &str) -> Result<DocumentPage, ReadError> {
    if !id_stays_in_document_area(page_id) {
        return Err(ReadError::NotFound(page_id.to_string()));
    }
    if bundle.list_concepts(Some(DOCUMENT_PAGES_PREFIX)).is_empty() {
        return Err(ReadError::NothingImported);
    }
    let path = match bundle.concept_file(page_id) {
        Ok(path) => path,
        Err(_) => return Err(ReadError::NotFound(page_id.to_string())),
    };
    if !path.exists() {
        return Err(ReadError::NotFound(page_id.to_string()));
    }
    let concept = bundle
        .read_concept(page_id)
        .map_err(|e| ReadError::Unreadable(e.to_string()))?;
    let toc = match concept.ext("doc_toc") {
        Some(Yaml::Array(entries)) => entries.iter().filter_map(toc_entry_of).collect(),
        _ => Vec::new(),
    };
    let title = concept.title.clone().unwrap_or_else(|| page_id.to_string());
    let page = DocumentPage {
        page_id: page_id.to_string(),
        title,
        source: concept
            .ext_str("doc_source")
            .unwrap_or_default()
            .to_string(),
        rel: concept.ext_str("doc_rel").map(String::from),
        format: concept
            .ext_str("doc_format")
            .unwrap_or("markdown")
            .to_string(),
        as_written: concept.ext_bool("doc_redacted") == Some(false),
        passages: concept.ext_f64("doc_passages").unwrap_or(0.0) as usize,
        toc,
        text: concept.body,
    };
    Ok(page)
}

fn toc_entry_of(entry: &Yaml) -> Option<ContentsEntry> {
    let Yaml::Hash(hash) = entry else {
        return None;
    };
    let level = match hash.get(&ys("level"))? {
        Yaml::Integer(i) => u8::try_from(*i).ok()?,
        Yaml::Real(s) => u8::try_from(s.parse::<f64>().ok()? as i64).ok()?,
        _ => return None,
    };
    let text = match hash.get(&ys("text"))? {
        Yaml::String(s) => s.clone(),
        _ => return None,
    };
    Some(ContentsEntry { level, text })
}

/// The stored table of contents as the `Contents:` nested list; empty when the
/// page carries no headings.
pub fn contents_block(toc: &[ContentsEntry]) -> String {
    if toc.is_empty() {
        return String::new();
    }
    let base = toc.iter().map(|entry| entry.level).min().unwrap_or(1);
    let mut out = String::from("Contents:");
    for entry in toc {
        out.push('\n');
        out.push_str(&"  ".repeat((entry.level - base) as usize));
        out.push_str("- ");
        out.push_str(&entry.text);
    }
    out
}

/// Heading paths of a page text in document order, empty paths left out.
pub fn section_paths(text: &str) -> Vec<String> {
    split_passages(text)
        .toc
        .into_iter()
        .filter(|entry| !entry.path.is_empty())
        .map(|entry| entry.path)
        .collect()
}

/// The text of one section: from its heading line to the next heading of the
/// same or a higher level, sub-headings included; the first section wins when
/// two share the heading path.
pub fn section_of(text: &str, section: &str) -> Option<String> {
    let split = split_passages(text);
    let lines: Vec<&str> = text.split('\n').collect();
    let found = split.toc.iter().find(|entry| entry.path == section)?;
    let start = found.line;
    let end = split
        .toc
        .iter()
        .skip_while(|entry| entry.line <= start)
        .find(|entry| entry.level <= found.level)
        .map(|entry| entry.line)
        .unwrap_or(lines.len());
    let mut slice = &lines[start..end.min(lines.len())];
    while slice.last().is_some_and(|line| line.trim().is_empty()) {
        slice = &slice[..slice.len() - 1];
    }
    Some(slice.join("\n"))
}

/// `text` cut at [`READ_MAX_CHARS`] characters plus the cut notice naming the
/// sections that begin after the cut, or the whole-page pointer when none does.
pub fn cap_read(page_id: &str, text: &str) -> (String, Option<String>) {
    let cut = match text.char_indices().nth(READ_MAX_CHARS) {
        Some((byte, _)) => byte,
        None => return (text.to_string(), None),
    };
    let shown = &text[..cut];
    let cut_line = shown.matches('\n').count();
    let first_after_cut = cut_line + usize::from(!shown.ends_with('\n'));
    let after: Vec<String> = split_passages(text)
        .toc
        .into_iter()
        .filter(|entry| entry.line >= first_after_cut && !entry.path.is_empty())
        .map(|entry| entry.path)
        .collect();
    let notice = if after.is_empty() {
        format!(
            "[Cut at {READ_MAX_CHARS} characters. No further section begins after the cut — \
             read the whole page with: cairn knowledge show {page_id}.]"
        )
    } else {
        let sections: Vec<String> = after
            .iter()
            .map(|path| format!("section=\"{path}\""))
            .collect();
        format!(
            "[Cut at {READ_MAX_CHARS} characters. Continue with {}.]",
            sections.join(", ")
        )
    };
    (text[..cut].to_string(), Some(notice))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page_text() -> String {
        "# Guide\nintro\n## Alpha\nalpha body\n### Deep\ndeep body\n## Beta\nbeta body\n"
            .to_string()
    }

    #[test]
    fn contents_block_nests_relative_to_the_first_level() {
        let toc = vec![
            ContentsEntry {
                level: 2,
                text: "Alpha".into(),
            },
            ContentsEntry {
                level: 3,
                text: "Deep".into(),
            },
            ContentsEntry {
                level: 2,
                text: "Beta".into(),
            },
        ];
        assert_eq!(contents_block(&toc), "Contents:\n- Alpha\n  - Deep\n- Beta");
        assert_eq!(contents_block(&[]), "");
    }

    #[test]
    fn section_of_takes_from_the_heading_to_the_next_same_or_higher_level() {
        let text = page_text();
        assert_eq!(
            section_of(&text, "Alpha"),
            Some("## Alpha\nalpha body\n### Deep\ndeep body".into())
        );
        assert_eq!(
            section_of(&text, "Alpha > Deep"),
            Some("### Deep\ndeep body".into())
        );
        assert_eq!(section_of(&text, "Beta"), Some("## Beta\nbeta body".into()));
        assert_eq!(section_of(&text, "Missing"), None);
        assert_eq!(section_paths(&text), ["Alpha", "Alpha > Deep", "Beta"]);
    }

    #[test]
    fn cap_read_cuts_at_the_bound_and_names_the_sections_after_it() {
        let text = format!(
            "## Early\n{}\n## Later\nlater body\n",
            "w".repeat(READ_MAX_CHARS + 400)
        );
        let (cut, notice) = cap_read("wiki/documents/p", &text);
        assert_eq!(cut.chars().count(), READ_MAX_CHARS);
        let notice = notice.expect("cut notice");
        assert!(
            notice.starts_with("[Cut at 16000 characters. Continue with section=\"Later\""),
            "{notice}"
        );
        let short = "## Head\nbody\n";
        assert_eq!(
            cap_read("wiki/documents/p", short),
            (short.to_string(), None)
        );
    }

    #[test]
    fn cap_read_names_a_section_that_begins_exactly_at_the_cut() {
        let text = format!(
            "## Early\n{}\n## Later\nlater body\n",
            "w".repeat(READ_MAX_CHARS - 10)
        );
        let (cut, notice) = cap_read("wiki/documents/p", &text);
        assert_eq!(cut.chars().count(), READ_MAX_CHARS);
        let notice = notice.expect("cut notice");
        assert!(
            notice.starts_with("[Cut at 16000 characters. Continue with section=\"Later\""),
            "{notice}"
        );
    }

    #[test]
    fn cap_read_points_to_the_whole_page_when_no_section_follows() {
        let text = "w".repeat(READ_MAX_CHARS + 10);
        let (cut, notice) = cap_read("wiki/documents/p", &text);
        assert_eq!(cut.chars().count(), READ_MAX_CHARS);
        assert_eq!(
            notice.expect("notice"),
            "[Cut at 16000 characters. No further section begins after the cut — read the whole page with: cairn knowledge show wiki/documents/p.]"
        );
    }
}
