//! The passage splitter: headings, passages, line spans and the table of contents of one page text.
//!
//! The heading and fence rules mirror the dashboard renderer's, so the two agree.

use crate::tools_documents::{PASSAGE_MAX_CHARS, PASSAGES_MAX};

/// One heading of the table of contents: level, text, heading path and its line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TocEntry {
    pub level: u8,
    pub text: String,
    pub path: String,
    pub line: usize,
}

/// One indexed piece of a page text: its heading path, text and line span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Passage {
    pub index: usize,
    pub heading_path: String,
    pub text: String,
    /// Inclusive first line of the passage in the page text.
    pub line_start: usize,
    /// Exclusive last line of the passage in the page text.
    pub line_end: usize,
}

/// The splitter's result: title heading, table of contents and the kept passages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Split {
    /// Text of the first heading; `None` when the text holds no heading.
    pub title: Option<String>,
    pub toc: Vec<TocEntry>,
    pub passages: Vec<Passage>,
    /// Passages dropped by the per-document cap.
    pub not_indexed: usize,
}

struct Heading {
    level: u8,
    text: String,
    line: usize,
}

/// Split `text` into passages at its headings, cut long passages, keep the first
/// [`PASSAGES_MAX`]. The first heading becomes the title and is left out of every
/// heading path; text before it and directly under it carries the empty path.
pub fn split_passages(text: &str) -> Split {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut headings: Vec<Heading> = Vec::new();
    let mut in_fence = false;
    for (line_index, line) in lines.iter().enumerate() {
        if is_fence(line) {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if let Some(level) = heading_level(line) {
            headings.push(Heading {
                level,
                text: heading_text(line),
                line: line_index,
            });
        }
    }
    let title = headings.first().map(|heading| heading.text.clone());
    let paths = heading_paths(&headings);
    let toc: Vec<TocEntry> = headings
        .iter()
        .enumerate()
        .skip(1)
        .map(|(position, heading)| TocEntry {
            level: heading.level,
            text: heading.text.clone(),
            path: paths[position].clone(),
            line: heading.line,
        })
        .collect();

    let mut regions: Vec<(usize, usize, &str)> = Vec::new();
    let first_heading_line = headings.first().map_or(lines.len(), |heading| heading.line);
    regions.push((0, first_heading_line, ""));
    for (position, heading) in headings.iter().enumerate() {
        let end = headings
            .get(position + 1)
            .map_or(lines.len(), |next| next.line);
        regions.push((heading.line + 1, end, paths[position].as_str()));
    }

    let mut passages = Vec::new();
    for (start, end, path) in regions {
        for (piece, line_start, line_end) in region_pieces(&lines[start..end], start) {
            passages.push(Passage {
                index: passages.len(),
                heading_path: path.to_string(),
                text: piece,
                line_start,
                line_end,
            });
        }
    }
    let not_indexed = passages.len().saturating_sub(PASSAGES_MAX);
    passages.truncate(PASSAGES_MAX);
    Split {
        title,
        toc,
        passages,
        not_indexed,
    }
}

/// A fence opens or closes when the line starts with three backticks and the
/// rest carries no whitespace, exactly as the dashboard renderer decides.
fn is_fence(line: &str) -> bool {
    line.strip_prefix("```")
        .is_some_and(|rest| !rest.trim_end().contains(char::is_whitespace))
}

/// Column-0 heading: one to six `#` followed by whitespace.
fn heading_level(line: &str) -> Option<u8> {
    let hashes = line.chars().take_while(|c| *c == '#').count();
    let level = u8::try_from(hashes).ok()?;
    (1..=6).contains(&level).then_some(level).filter(|level| {
        line.chars()
            .nth(*level as usize)
            .is_some_and(char::is_whitespace)
    })
}

/// The heading line without hashes and inline markup: links reduced to their
/// label, paired backticks dropped, `*` runs dropped, `_` kept only between
/// word characters.
fn heading_text(line: &str) -> String {
    let hashes = line.chars().take_while(|c| *c == '#').count();
    let plain = strip_links(line[hashes..].trim());
    let plain = strip_paired_backticks(&plain);
    drop_stars_and_lone_underscores(&plain)
}

fn strip_links(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < chars.len() {
        if chars[at] == '['
            && let Some(close) = chars[at + 1..].iter().position(|c| *c == ']')
        {
            let close = at + 1 + close;
            if chars.get(close + 1) == Some(&'(')
                && let Some(paren) = chars[close + 2..].iter().position(|c| *c == ')')
            {
                for c in &chars[at + 1..close] {
                    out.push(*c);
                }
                at = close + 2 + paren + 1;
                continue;
            }
        }
        out.push(chars[at]);
        at += 1;
    }
    out
}

fn strip_paired_backticks(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < chars.len() {
        if chars[at] == '`'
            && let Some(close) = chars[at + 1..].iter().position(|c| *c == '`')
        {
            for c in &chars[at + 1..at + 1 + close] {
                out.push(*c);
            }
            at += close + 2;
            continue;
        }
        out.push(chars[at]);
        at += 1;
    }
    out
}

fn drop_stars_and_lone_underscores(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (at, c) in chars.iter().enumerate() {
        match c {
            '*' => {}
            '_' => {
                let between = out.chars().next_back().is_some_and(char::is_alphanumeric)
                    && chars.get(at + 1).is_some_and(|c| c.is_alphanumeric());
                if between {
                    out.push('_');
                }
            }
            _ => out.push(*c),
        }
    }
    out
}

/// Heading path per heading: enclosing texts outermost first joined with
/// ` > `, the title heading (index 0) left out, and empty for the title itself.
fn heading_paths(headings: &[Heading]) -> Vec<String> {
    let mut paths = Vec::with_capacity(headings.len());
    let mut stack: Vec<(usize, u8, &str)> = Vec::new();
    for (position, heading) in headings.iter().enumerate() {
        while stack
            .last()
            .is_some_and(|(_, level, _)| *level >= heading.level)
        {
            stack.pop();
        }
        let path = if position == 0 {
            String::new()
        } else {
            let mut parts: Vec<&str> = stack
                .iter()
                .filter(|(index, _, _)| *index != 0)
                .map(|(_, _, text)| *text)
                .collect();
            parts.push(&heading.text);
            parts.join(" > ")
        };
        paths.push(path);
        stack.push((position, heading.level, heading.text.as_str()));
    }
    paths
}

/// The passage pieces of one region: blank-edge lines dropped, a piece longer
/// than [`PASSAGE_MAX_CHARS`] cut into consecutive pieces at line boundaries or
/// mid-line; a cut inserts no separator, so mid-line pieces concatenate plainly.
fn region_pieces(lines: &[&str], base_line: usize) -> Vec<(String, usize, usize)> {
    let mut start = 0;
    let mut end = lines.len();
    while start < end && lines[start].trim().is_empty() {
        start += 1;
    }
    while end > start && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    if start == end {
        return Vec::new();
    }

    let mut segments: Vec<(&str, usize)> = Vec::new();
    for (offset, line) in lines[start..end].iter().enumerate() {
        let line_index = start + offset + base_line;
        let mut rest = *line;
        loop {
            let cut = match rest.char_indices().nth(PASSAGE_MAX_CHARS) {
                Some((byte, _)) => byte,
                None => {
                    segments.push((rest, line_index));
                    break;
                }
            };
            segments.push((&rest[..cut], line_index));
            rest = &rest[cut..];
        }
    }

    let mut pieces: Vec<(String, usize, usize)> = Vec::new();
    let mut current = String::new();
    let mut current_len = 0usize;
    let mut piece_start = 0;
    let mut piece_end = 0;
    for (segment, line_index) in segments {
        let grown = current_len + usize::from(!current.is_empty()) + segment.chars().count();
        if !current.is_empty() && grown > PASSAGE_MAX_CHARS {
            pieces.push((std::mem::take(&mut current), piece_start, piece_end));
        }
        if current.is_empty() {
            piece_start = line_index;
        } else {
            current.push('\n');
        }
        current.push_str(segment);
        current_len = current.chars().count();
        piece_end = line_index + 1;
    }
    if !current.is_empty() {
        pieces.push((current, piece_start, piece_end));
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passages_follow_headings_fences_and_paths() {
        let text = "intro line\n# Title\nunder title\n## One\none text\n```rust\n# not a heading\n```\n### Two\n\ntwo text\n";
        let split = split_passages(text);
        assert_eq!(split.title.as_deref(), Some("Title"));
        assert_eq!(split.toc.len(), 2);
        assert_eq!(split.toc[0].path, "One");
        assert_eq!(split.toc[1].path, "One > Two");
        let paths: Vec<&str> = split
            .passages
            .iter()
            .map(|passage| passage.heading_path.as_str())
            .collect();
        assert_eq!(paths, ["", "", "One", "One > Two"]);
        assert_eq!(
            split.passages[2].text,
            "one text\n```rust\n# not a heading\n```"
        );
        assert_eq!(split.passages[3].text, "two text");
        assert_eq!(split.not_indexed, 0);
    }

    #[test]
    fn a_long_passage_is_cut_without_loss_or_repetition() {
        let line = "x".repeat(4_096);
        let text = format!(
            "# T\n{line}\n\n## S\n{}\n{}",
            "y".repeat(1_500),
            "y".repeat(1_500)
        );
        let split = split_passages(&text);
        let pieces: Vec<&Passage> = split.passages.iter().collect();
        assert_eq!(pieces.len(), 4);
        assert_eq!(pieces[0].text.chars().count(), PASSAGE_MAX_CHARS);
        assert_eq!(pieces[1].text.chars().count(), PASSAGE_MAX_CHARS);
        assert_eq!(pieces[2].text.chars().count(), 1_500);
        assert_eq!(pieces[3].text.chars().count(), 1_500);
        assert_eq!((pieces[0].line_start, pieces[0].line_end), (1, 2));
        assert_eq!((pieces[1].line_start, pieces[1].line_end), (1, 2));
        assert_eq!((pieces[2].line_start, pieces[2].line_end), (4, 5));
        assert_eq!((pieces[3].line_start, pieces[3].line_end), (5, 6));
        assert_eq!(split.passages[0].heading_path, "");
        assert_eq!(split.passages[2].heading_path, "S");
        // A cut inside a line leaves no separator between its pieces.
        assert_eq!(format!("{}{}", pieces[0].text, pieces[1].text), line);
    }

    #[test]
    fn inline_markup_and_underscore_rules_shape_heading_text() {
        assert_eq!(
            heading_text("## `code` and [link](x) **bold** snake_case end_"),
            "code and link bold snake_case end"
        );
        assert_eq!(heading_level("####### seven"), None);
        assert_eq!(heading_level("nohash"), None);
        assert_eq!(heading_level("##nospace"), None);
        assert_eq!(heading_level("### three"), Some(3));
    }

    #[test]
    fn cap_keeps_the_first_two_thousand_passages() {
        let mut text = String::from("# T\n");
        for k in 0..(PASSAGES_MAX + 50) {
            text.push_str(&format!("## S{k}\nword{k}\n"));
        }
        let split = split_passages(&text);
        assert_eq!(split.passages.len(), PASSAGES_MAX);
        assert_eq!(split.not_indexed, 50);
        assert_eq!(split.passages[0].heading_path, "S0");
        assert_eq!(split.passages[0].text, "word0");
    }
}
