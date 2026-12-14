//! The document keyword leg's tokenizer (D-014): Unicode words of two characters
//! or more, no stop-word list, whole-word matching only.

/// Each word of `text` in order: a maximal run of alphanumeric characters.
pub fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
}

/// The distinct lowercased words of `query` that are two characters or more,
/// in order of first appearance.
pub fn query_words(query: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in words(query) {
        if word.chars().count() < 2 {
            continue;
        }
        let lowered = word.to_lowercase();
        if !out.contains(&lowered) {
            out.push(lowered);
        }
    }
    out
}

/// How many of `query_words` equal a whole word of the heading path or of the
/// text. Matching is never by substring; ASCII words compare in place.
pub fn occurrences(heading_path: &str, text: &str, query_words: &[String]) -> usize {
    if query_words.is_empty() {
        return 0;
    }
    let mut matched = vec![false; query_words.len()];
    let mut found = 0;
    for word in words(heading_path).chain(words(text)) {
        if word.chars().count() < 2 {
            continue;
        }
        for (slot, query) in matched.iter_mut().zip(query_words.iter()) {
            if *slot {
                continue;
            }
            let hit = if word.is_ascii() {
                word.eq_ignore_ascii_case(query)
            } else {
                word.to_lowercase().as_str() == query.as_str()
            };
            if hit {
                *slot = true;
                found += 1;
                break;
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_words_keep_two_character_unicode_words_and_deduplicate() {
        assert_eq!(
            query_words("AI and the AI act, caf\u{e9}"),
            ["ai", "and", "the", "act", "caf\u{e9}"]
        );
        assert_eq!(query_words("a b ! ?"), Vec::<String>::new());
    }

    #[test]
    fn occurrences_counts_whole_words_only_across_heading_and_text() {
        let words = query_words("cat AI");
        assert_eq!(occurrences("Pets > Cat", "concatenate catalog", &words), 1);
        assert_eq!(occurrences("", "the CAT sat", &words), 1);
        assert_eq!(occurrences("", "ai ai ai", &query_words("AI")), 1);
        assert_eq!(occurrences("", "everything", &[]), 0);
        let unicode = query_words("caf\u{e9} na\u{ef}ve");
        assert_eq!(
            occurrences("a caf\u{e9} in Ca\u{ef}", "na\u{ef}ve talk", &unicode),
            2
        );
    }
}
