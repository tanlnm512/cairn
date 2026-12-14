//! Imported document pages: the passage splitter, the keyword leg, the importer, passage search, read.

pub mod import;
pub mod keywords;
pub mod read;
pub mod search;
pub mod split;

/// Longest one passage may run before it is cut into consecutive pieces.
pub const PASSAGE_MAX_CHARS: usize = 2_048;
/// Passages one document keeps; the rest are reported as not indexed.
pub const PASSAGES_MAX: usize = 2_000;
/// Length of the excerpt shown beside a search result.
pub const EXCERPT_CHARS: usize = 200;
/// Document text one `wiki_read` answer carries.
pub const READ_MAX_CHARS: usize = 16_000;
/// Splitter version stamped on every stored passage vector.
pub const SPLIT_VER: i64 = 1;

/// First 200 characters of a passage on one line; when the passage is longer,
/// the piece is cut back to its last space if the cut falls inside a word, and
/// `…` is appended.
pub fn excerpt(text: &str) -> String {
    let flat = text.replace(['\n', '\r'], " ");
    let mut chars = flat.chars();
    let head: String = chars.by_ref().take(EXCERPT_CHARS).collect();
    if chars.next().is_none() {
        return flat;
    }
    let piece = if head.ends_with(' ') {
        head.as_str()
    } else {
        match head.rfind(' ') {
            Some(pos) => &head[..pos],
            None => head.as_str(),
        }
    };
    format!("{piece}\u{2026}")
}

/// True when `id` names a page inside the document area even after its `..`
/// segments collapse; the plain prefix check alone accepts ids that climb out
/// of it, and a page request must never reach another area of the bundle.
pub fn id_stays_in_document_area(id: &str) -> bool {
    let Some(rest) = id.strip_prefix(crate::tools_km::DOCUMENT_PAGES_PREFIX) else {
        return false;
    };
    let mut depth = 0usize;
    for part in rest.split('/') {
        match part {
            ".." => match depth.checked_sub(1) {
                Some(next) => depth = next,
                None => return false,
            },
            "." | "" => {}
            _ => depth += 1,
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_stays_in_document_area_rejects_ids_that_climb_out() {
        assert!(id_stays_in_document_area("wiki/documents/doc"));
        assert!(id_stays_in_document_area("wiki/documents/deep/doc"));
        assert!(!id_stays_in_document_area("compass/alpha"));
        assert!(!id_stays_in_document_area("wiki/documents/.."));
        assert!(!id_stays_in_document_area(
            "wiki/documents/../../memory/tribal/note"
        ));
    }

    #[test]
    fn excerpt_shortens_at_a_word_boundary_and_appends_an_ellipsis() {
        assert_eq!(excerpt("short passage"), "short passage");
        let long = "word ".repeat(60);
        let cut = excerpt(long.trim_end());
        assert_eq!(cut, format!("{}\u{2026}", "word ".repeat(40)));
        assert_eq!(excerpt("line one\nline two"), "line one line two");
        let unbroken = "w".repeat(EXCERPT_CHARS + 10);
        assert_eq!(
            excerpt(&unbroken),
            format!("{}\u{2026}", "w".repeat(EXCERPT_CHARS))
        );
    }
}
