//! Escape-first markdown renderer for wiki/knowledge/memory bodies.

use std::collections::HashMap;

/// Leftmost inline token: code spans first at a tie, so a link inside a
/// span is atomic; otherwise whichever kind starts first.
#[derive(Debug)]
enum InlineToken<'a> {
    Code(&'a str),
    Link { label: &'a str, target: &'a str },
}

fn next_inline_token(text: &str) -> Option<(InlineToken<'_>, usize, usize)> {
    let code = text.find('`').and_then(|start| {
        text[start + 1..]
            .find('`')
            .map(|rest| (start, start + 1 + rest))
    });
    let mut link: Option<(InlineToken<'_>, usize, usize)> = None;
    let mut search = 0;
    while let Some(open) = text[search..].find('[') {
        let open = search + open;
        search = open + 1;
        let Some(close) = text[open + 1..].find(']') else {
            break;
        };
        let close = open + 1 + close;
        let label = &text[open + 1..close];
        if label.is_empty() || close + 1 >= text.len() || text.as_bytes()[close + 1] != b'(' {
            continue;
        }
        let Some(paren) = text[close + 2..].find(')') else {
            continue;
        };
        let target = &text[close + 2..close + 2 + paren];
        if target.is_empty() || target.contains(' ') {
            continue;
        }
        link = Some((
            InlineToken::Link { label, target },
            open,
            close + 2 + paren + 1,
        ));
        break;
    }
    match (code, link) {
        (Some((cstart, _)), Some((lval, lstart, lend))) if lstart < cstart => {
            Some((lval, lstart, lend))
        }
        (Some((start, end)), _) => Some((InlineToken::Code(&text[start + 1..end]), start, end + 1)),
        (None, Some(found)) => Some(found),
        (None, None) => None,
    }
}

/// Inline pass over escaped text: code spans, allowlisted links, handler-built
/// `doc_links` hrefs; everything else stays escaped literal text.
fn inline(
    escaped_text: &str,
    link_map: &HashMap<String, String>,
    doc_links: &HashMap<String, String>,
) -> String {
    let mut out = String::new();
    let mut rest = escaped_text;
    while let Some((token, start, end)) = next_inline_token(rest) {
        out.push_str(&rest[..start]);
        match token {
            InlineToken::Code(code) => match link_map.get(code) {
                Some(href) => {
                    out.push_str(&format!(
                        "<a class=\"code-ref\" href=\"{}\"><code>{code}</code></a>",
                        html_escape(href, true)
                    ));
                }
                None => out.push_str(&format!("<code>{code}</code>")),
            },
            InlineToken::Link { label, target } => {
                if let Some(href) = doc_links.get(target) {
                    out.push_str(&format!(
                        "<a href=\"{}\">{label}</a>",
                        href.replace('"', "&quot;")
                    ));
                } else if target.starts_with("http://")
                    || target.starts_with("https://")
                    || site_path(target)
                    || target.starts_with('#')
                {
                    out.push_str(&format!(
                        "<a href=\"{}\">{label}</a>",
                        target.replace('"', "&quot;")
                    ));
                } else {
                    out.push_str(&rest[start..end]);
                }
            }
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// A same-origin path: one leading `/`, with no second separator once `\`,
/// whitespace, and control characters are normalized away.
pub(super) fn site_path(target: &str) -> bool {
    target.strip_prefix('/').is_some_and(|rest| {
        !rest
            .chars()
            .map(|c| if c == '\\' { '/' } else { c })
            .find(|c| !c.is_ascii_whitespace() && !c.is_control())
            .is_some_and(|c| c == '/')
    })
}

pub fn html_escape(text: &str, quote: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if quote => out.push_str("&quot;"),
            '\'' if quote => out.push_str("&#x27;"),
            other => out.push(other),
        }
    }
    out
}

/// The inverse of `html_escape(.., false)`: the three entities it emits,
/// decoded in one pass, so `&amp;lt;` reads back `&lt;`, never `<`.
pub fn html_unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        if let Some(after) = tail.strip_prefix("&amp;") {
            out.push('&');
            rest = after;
        } else if let Some(after) = tail.strip_prefix("&lt;") {
            out.push('<');
            rest = after;
        } else if let Some(after) = tail.strip_prefix("&gt;") {
            out.push('>');
            rest = after;
        } else {
            out.push('&');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

/// Deterministic heading slug; an all-symbol heading reads `section`.
fn slugify(text: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in text.to_lowercase().chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            slug.push(ch);
            last_dash = false;
        } else if !last_dash {
            slug.push('-');
            last_dash = true;
        }
    }
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() {
        "section".into()
    } else {
        slug
    }
}

fn next_slug(counts: &mut HashMap<String, usize>, text: &str) -> String {
    let base = slugify(text);
    let seen = counts.entry(base.clone()).or_insert(0);
    let slug = if *seen == 0 {
        base.clone()
    } else {
        format!("{base}-{seen}")
    };
    *seen += 1;
    slug
}

/// Drop paired code-span backticks, keep lone ones.
fn strip_code_spans(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('`') {
        match rest[start + 1..].find('`') {
            Some(end) => {
                out.push_str(&rest[..start]);
                out.push_str(&rest[start + 1..start + 1 + end]);
                rest = &rest[start + end + 2..];
            }
            None => break,
        }
    }
    out.push_str(rest);
    out
}

/// Unescaped-pipe split (backslash-pipe stays a literal cell character).
fn split_row(row: &str) -> Vec<String> {
    let mut cells: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut chars = row.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' if chars.peek() == Some(&'|') => {
                current.push('|');
                chars.next();
            }
            '|' => {
                cells.push(current.trim().to_string());
                current.clear();
            }
            other => current.push(other),
        }
    }
    cells.push(current.trim().to_string());
    if cells.first().is_some_and(|c| c.is_empty()) {
        cells.remove(0);
    }
    if cells.last().is_some_and(|c| c.is_empty()) {
        cells.pop();
    }
    cells
}

fn column_alignment(delim: &str) -> Vec<Option<&'static str>> {
    split_row(delim)
        .iter()
        .map(|cell| {
            let left = cell.starts_with(':');
            let right = cell.ends_with(':');
            match (left, right) {
                (true, true) => Some("text-align:center"),
                (true, false) => Some("text-align:left"),
                (false, true) => Some("text-align:right"),
                _ => None,
            }
        })
        .collect()
}

fn emit_table_row(
    row: &str,
    tag: &str,
    align: &[Option<&str>],
    link_map: &HashMap<String, String>,
    doc_links: &HashMap<String, String>,
) -> String {
    let cells: Vec<String> = split_row(row)
        .iter()
        .enumerate()
        .map(|(i, cell)| {
            let text = inline(cell, link_map, doc_links);
            match align.get(i).copied().flatten() {
                Some(style) => format!("<{tag} style=\"{style}\">{text}</{tag}>"),
                None => format!("<{tag}>{text}</{tag}>"),
            }
        })
        .collect();
    format!("<tr>{}</tr>", cells.concat())
}

fn is_delim_row(line: &str) -> bool {
    // ^\|?\s*:?-{3,}:?\s*(\|\s*:?-{3,}:?\s*)*\|?$ over the escaped line.
    let trimmed = line.trim();
    let trimmed = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let trimmed = trimmed.strip_suffix('|').unwrap_or(trimmed);
    if trimmed.is_empty() {
        return false;
    }
    trimmed.split('|').all(|cell| {
        let cell = cell.trim();
        let cell = cell.strip_prefix(':').unwrap_or(cell);
        let cell = cell.strip_suffix(':').unwrap_or(cell);
        cell.len() >= 3 && cell.bytes().all(|b| b == b'-')
    })
}

fn has_unescaped_pipe(line: &str) -> bool {
    let mut chars = line.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            chars.next();
        } else if ch == '|' {
            return true;
        }
    }
    false
}

/// One rendered block and the span of source lines it was built from
/// (inclusive first, exclusive last).
struct Block {
    html: String,
    span: (usize, usize),
}

/// The passage a result opened: its index and its source-line span; the
/// reading view wraps the blocks it meets in one marked, focusable wrapper.
pub struct PassageMark {
    pub index: usize,
    pub start: usize,
    pub end: usize,
}

/// `(html, toc)`: rendered body plus the h2/h3 outline as
/// `[{level, text, anchor}]` with anchors matching the emitted heading ids.
pub fn render_markdown_with_toc(
    text: &str,
    link_map: &HashMap<String, String>,
) -> (String, Vec<serde_json::Value>) {
    let (html, toc, _) = render_core(text, link_map, &HashMap::new(), false, None);
    (html, toc)
}

/// Document mode of the renderer (FR-017, D-008): the title heading emits
/// nothing, every other heading renders one level deeper (six at most), the
/// outline covers every level, and the blocks meeting `mark` are wrapped once.
pub fn render_document(
    text: &str,
    link_map: &HashMap<String, String>,
    doc_links: &HashMap<String, String>,
    mark: Option<&PassageMark>,
) -> (String, Vec<serde_json::Value>) {
    let (html, _, outline) = render_core(text, link_map, doc_links, true, mark);
    (html, outline)
}

/// Anchors the document-mode renderer would emit for `text`'s headings, in
/// document order; the first heading (the page title) carries none.
pub fn heading_anchors(text: &str) -> Vec<String> {
    let mut counts = HashMap::new();
    let mut anchors = Vec::new();
    let mut seen_first = false;
    let mut in_fence = false;
    for raw in text.split('\n') {
        let fence = raw
            .strip_prefix("```")
            .is_some_and(|rest| !rest.trim_end().contains(char::is_whitespace));
        if in_fence {
            in_fence = !fence;
            continue;
        }
        if fence {
            in_fence = true;
            continue;
        }
        let hashes = raw.chars().take_while(|c| *c == '#').count();
        let is_heading =
            (1..=6).contains(&hashes) && raw.chars().nth(hashes).is_some_and(char::is_whitespace);
        if !is_heading {
            continue;
        }
        if !seen_first {
            seen_first = true;
            continue;
        }
        anchors.push(next_slug(&mut counts, raw[hashes..].trim_start()));
    }
    anchors
}

/// The anchor of the heading `fragment` names in a document-mode rendering of
/// `text`; the fragment is compared in its own slug form.
pub fn fragment_anchor(text: &str, fragment: &str) -> Option<String> {
    let wanted = slugify(fragment);
    heading_anchors(text)
        .into_iter()
        .find(|anchor| *anchor == wanted)
}

/// Inline-link targets of `text` as the renderer sees them (escaped), outside
/// fences, in first-appearance order.
pub fn inline_link_targets(text: &str) -> Vec<String> {
    let mut targets: Vec<String> = Vec::new();
    let mut in_fence = false;
    for raw in text.split('\n') {
        let fence = raw
            .strip_prefix("```")
            .is_some_and(|rest| !rest.trim_end().contains(char::is_whitespace));
        if in_fence {
            in_fence = !fence;
            continue;
        }
        if fence {
            in_fence = true;
            continue;
        }
        let mut rest = html_escape(raw, false);
        while let Some((token, _, end)) = next_inline_token(&rest) {
            if let InlineToken::Link { target, .. } = token
                && !targets.iter().any(|seen| seen.as_str() == target)
            {
                targets.push(target.to_string());
            }
            rest = rest[end..].to_string();
        }
    }
    targets
}

/// The one renderer over both modes; every emitted block carries its source
/// line span so the document mode can wrap a marked passage.
#[allow(unused_assignments)]
fn render_core(
    text: &str,
    link_map: &HashMap<String, String>,
    doc_links: &HashMap<String, String>,
    document: bool,
    mark: Option<&PassageMark>,
) -> (String, Vec<serde_json::Value>, Vec<serde_json::Value>) {
    let mut blocks: Vec<Block> = Vec::new();
    let mut toc: Vec<serde_json::Value> = Vec::new();
    let mut outline: Vec<serde_json::Value> = Vec::new();
    let mut slug_counts: HashMap<String, usize> = HashMap::new();
    let mut paragraph: Vec<(String, usize)> = Vec::new();
    let mut items: Vec<(String, usize)> = Vec::new();
    let mut fence_lang: Option<String> = None;
    let mut fence_start = 0usize;
    let mut fence_lines: Vec<String> = Vec::new();
    let mut table_cols: Option<usize> = None;
    let mut table_align: Vec<Option<&str>> = Vec::new();
    let mut table_rows: Vec<(String, usize)> = Vec::new();
    let mut title_heading_seen = false;

    macro_rules! flush_paragraph {
        () => {
            if !paragraph.is_empty() {
                let joined = paragraph
                    .iter()
                    .map(|(line, _)| line.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                let span = (
                    paragraph.first().map(|(_, l)| *l).unwrap_or(0),
                    paragraph.last().map(|(_, l)| *l + 1).unwrap_or(0),
                );
                blocks.push(Block {
                    html: format!("<p>{}</p>", inline(&joined, link_map, doc_links)),
                    span,
                });
                paragraph.clear();
            }
        };
    }
    macro_rules! flush_list {
        () => {
            if !items.is_empty() {
                let lis: Vec<String> = items
                    .iter()
                    .map(|(item, _)| format!("<li>{}</li>", inline(item, link_map, doc_links)))
                    .collect();
                let span = (
                    items.first().map(|(_, l)| *l).unwrap_or(0),
                    items.last().map(|(_, l)| *l + 1).unwrap_or(0),
                );
                blocks.push(Block {
                    html: format!("<ul>{}</ul>", lis.concat()),
                    span,
                });
                items.clear();
            }
        };
    }
    macro_rules! flush_table {
        () => {
            if let Some(cols) = table_cols {
                let (header, _) = &table_rows[0];
                let body = &table_rows[2..];
                if body.iter().all(|(row, _)| split_row(row).len() == cols) {
                    let span = (
                        table_rows.first().map(|(_, l)| *l).unwrap_or(0),
                        table_rows.last().map(|(_, l)| *l + 1).unwrap_or(0),
                    );
                    let mut html = String::from("<table>\n");
                    html.push_str(&emit_table_row(
                        header,
                        "th",
                        &table_align,
                        link_map,
                        doc_links,
                    ));
                    for (row, _) in body {
                        html.push('\n');
                        html.push_str(&emit_table_row(
                            row,
                            "td",
                            &table_align,
                            link_map,
                            doc_links,
                        ));
                    }
                    html.push('\n');
                    html.push_str("</table>");
                    blocks.push(Block { html, span });
                } else {
                    paragraph.extend(table_rows.iter().cloned());
                }
                table_align.clear();
                table_rows.clear();
                table_cols = None;
            }
        };
    }
    macro_rules! push_fence {
        ($lang:expr, $end:expr) => {
            let body = fence_lines.join("\n");
            let html = if $lang == "mermaid" && !document {
                format!("<pre class=\"mermaid\">{body}</pre>")
            } else {
                format!("<pre><code>{body}</code></pre>")
            };
            blocks.push(Block {
                html,
                span: (fence_start, $end),
            });
        };
    }

    for (index, raw) in text.split('\n').enumerate() {
        let line = html_escape(raw, false);
        let fence = line
            .strip_prefix("```")
            .map(|rest| rest.trim_end())
            .filter(|lang| !lang.contains(char::is_whitespace))
            .map(|lang| lang.to_string());
        if let Some(lang) = &fence_lang {
            if fence.is_some() {
                push_fence!(lang, index + 1);
                fence_lang = None;
                fence_lines.clear();
            } else {
                fence_lines.push(line.clone());
            }
            continue;
        }
        if fence.is_some() {
            flush_table!();
            flush_paragraph!();
            flush_list!();
            fence_lang = fence.clone();
            fence_start = index;
            continue;
        }
        if table_cols.is_some() {
            if !line.trim().is_empty() && has_unescaped_pipe(&line) {
                table_rows.push((line.trim().to_string(), index));
                continue;
            }
            flush_table!();
        }
        let heading_level = line
            .strip_prefix('#')
            .map(|rest| 1 + rest.chars().take_while(|c| *c == '#').count())
            .filter(|level| {
                *level <= 6 && line.chars().nth(*level).is_some_and(char::is_whitespace)
            });
        if let Some(level) = heading_level {
            flush_paragraph!();
            flush_list!();
            let escaped_title = line[level..].trim_start();
            let raw_title = raw[level..].trim_start();
            if document {
                if !title_heading_seen {
                    title_heading_seen = true;
                    continue;
                }
                let shown = (level + 1).min(6);
                let anchor = next_slug(&mut slug_counts, raw_title);
                blocks.push(Block {
                    html: format!(
                        "<h{shown} id=\"{anchor}\">{}</h{shown}>",
                        inline(escaped_title, link_map, doc_links)
                    ),
                    span: (index, index + 1),
                });
                outline.push(serde_json::json!({
                    "level": shown,
                    "text": strip_code_spans(raw_title),
                    "anchor": anchor,
                }));
                continue;
            }
            let anchor = next_slug(&mut slug_counts, raw_title);
            blocks.push(Block {
                html: format!(
                    "<h{level} id=\"{anchor}\">{}</h{level}>",
                    inline(escaped_title, link_map, doc_links)
                ),
                span: (index, index + 1),
            });
            if level == 2 || level == 3 {
                let text = strip_code_spans(raw_title);
                toc.push(serde_json::json!({"level": level, "text": text, "anchor": anchor}));
            }
            continue;
        }
        if !paragraph.is_empty() && is_delim_row(&line) {
            let (last_line, _) = paragraph.last().unwrap();
            let header_cells = split_row(last_line);
            let align = column_alignment(&line);
            if has_unescaped_pipe(last_line) && header_cells.len() == align.len() {
                let header = paragraph.pop().unwrap();
                flush_paragraph!();
                flush_list!();
                table_cols = Some(header_cells.len());
                table_align = align;
                table_rows = vec![header, (line.trim().to_string(), index)];
                continue;
            }
        }
        let list_item = line
            .strip_prefix('-')
            .map(|rest| rest.trim_start())
            .filter(|_| line[1..].starts_with(char::is_whitespace));
        if let Some(item) = list_item {
            flush_paragraph!();
            items.push((item.to_string(), index));
            continue;
        }
        if line.trim().is_empty() {
            flush_paragraph!();
            flush_list!();
            continue;
        }
        flush_list!();
        paragraph.push((line.trim().to_string(), index));
    }

    if let Some(lang) = &fence_lang {
        let total = text.split('\n').count();
        push_fence!(lang, total);
    }
    flush_table!();
    flush_paragraph!();
    flush_list!();
    (join_blocks(&blocks, mark), toc, outline)
}

/// Blocks joined with newlines; the blocks meeting the marked span sit inside
/// one labelled, focusable wrapper (FR-018).
fn join_blocks(blocks: &[Block], mark: Option<&PassageMark>) -> String {
    let Some(mark) = mark else {
        return blocks
            .iter()
            .map(|block| block.html.as_str())
            .collect::<Vec<_>>()
            .join("\n");
    };
    let meets = |block: &Block| block.span.0 < mark.end && mark.start < block.span.1;
    let mut out: Vec<String> = Vec::new();
    let mut index = 0;
    while index < blocks.len() {
        if !meets(&blocks[index]) {
            out.push(blocks[index].html.clone());
            index += 1;
            continue;
        }
        out.push(format!(
            "<div class=\"doc-passage is-matched\" id=\"passage-{}\" tabindex=\"-1\">\
             <p class=\"doc-passage-label\">Matched passage</p>",
            mark.index
        ));
        while index < blocks.len() && meets(&blocks[index]) {
            out.push(blocks[index].html.clone());
            index += 1;
        }
        out.push("</div>".into());
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn headings_slugs_and_toc_stay_aligned() {
        let (html, toc) = render_markdown_with_toc(
            "# Title\n\n## One **bright** day\n\n### `code` head\n\n### one\n\ntext\n",
            &HashMap::new(),
        );
        assert!(html.contains("<h1 id=\"title\">Title</h1>"), "{html}");
        assert!(html.contains("<h2 id=\"one-bright-day\">"), "{html}");
        assert!(html.contains("<h3 id=\"code-head\">"), "{html}");
        assert!(html.contains("<h3 id=\"one\">"), "{html}");
        assert_eq!(toc.len(), 3);
        assert_eq!(
            toc[0],
            json!({"level": 2, "text": "One **bright** day", "anchor": "one-bright-day"})
        );
        assert_eq!(toc[1]["text"], "code head");
        assert_eq!(toc[2]["anchor"], "one");
    }

    #[test]
    fn repeated_headings_get_suffixes() {
        let (html, _) = render_markdown_with_toc("## a\n\n## a\n\n## a\n", &HashMap::new());
        assert!(html.contains("id=\"a\""));
        assert!(html.contains("id=\"a-1\""));
        assert!(html.contains("id=\"a-2\""));
    }

    #[test]
    fn code_spans_links_and_ref_map() {
        let mut map = HashMap::new();
        map.insert("explore".to_string(), "/graph?scope=symbol".to_string());
        let (html, _) = render_markdown_with_toc(
            "See `explore` and [docs](https://x.io) and [bad](javascript:x) and [proto](//evil.io/x) \
             and [bs](/\\evil.io) and [tab](/\t/evil.io) and `[y](/z)`.\n\n\
             - `[w](/v)`\n\
             - [a](https://q/[b](https://r/onmouseover=alert//)c)\n",
            &map,
        );
        assert!(
            html.contains(
                "<a class=\"code-ref\" href=\"/graph?scope=symbol\"><code>explore</code></a>"
            ),
            "{html}"
        );
        assert!(html.contains("<a href=\"https://x.io\">docs</a>"), "{html}");
        assert!(html.contains("[bad](javascript:x)"), "{html}");
        assert!(html.contains("[proto](//evil.io/x)"), "{html}");
        assert!(html.contains("[bs](/\\evil.io)"), "{html}");
        assert!(html.contains("[tab](/\t/evil.io)"), "{html}");
        assert!(html.contains("<code>[y](/z)</code>"), "{html}");
        assert!(html.contains("<li><code>[w](/v)</code></li>"), "{html}");
        assert!(!html.contains("<a href=\"https://q/<a"), "{html}");
        assert!(!html.contains("evil.io\">"), "{html}");
    }

    #[test]
    fn tables_and_fences_render() {
        let body = "| a | b |\n| --- | ---: |\n| 1 | 2 |\n\n```python\nx < 1\n```\n";
        let (html, _) = render_markdown_with_toc(body, &HashMap::new());
        assert!(html.contains("<table>\n<tr><th>a</th><th style=\"text-align:right\">b</th></tr>\n<tr><td>1</td><td style=\"text-align:right\">2</td></tr>\n</table>"), "{html}");
        assert!(html.contains("<td>1</td>"));
        assert!(html.contains("<pre><code>x &lt; 1</code></pre>"), "{html}");
    }

    #[test]
    fn mermaid_fence_gets_the_client_class() {
        let (html, _) = render_markdown_with_toc("```mermaid\ngraph TD\n```\n", &HashMap::new());
        assert!(
            html.contains("<pre class=\"mermaid\">graph TD</pre>"),
            "{html}"
        );
    }

    #[test]
    fn document_mode_shifts_headings_and_never_runs_mermaid() {
        let text = "# Guide\nintro\n## Alpha\nalpha\n```mermaid\ngraph TD\n```\n###### Deep\nsix\n";
        let (html, outline) = render_document(text, &HashMap::new(), &HashMap::new(), None);
        assert!(
            !html.contains("<h1"),
            "the title heading emits nothing: {html}"
        );
        assert!(html.contains("<h3 id=\"alpha\">Alpha</h3>"), "{html}");
        assert!(html.contains("<h6 id=\"deep\">Deep</h6>"), "{html}");
        assert!(!html.contains("class=\"mermaid\""), "{html}");
        assert!(html.contains("<pre><code>graph TD</code></pre>"), "{html}");
        assert_eq!(outline.len(), 2);
        assert_eq!(outline[0]["level"], 3);
    }

    #[test]
    fn the_marked_passage_wraps_only_the_blocks_it_meets() {
        let text = "# T\n## One\none body\n\n## Two\ntwo body\n";
        let mark = PassageMark {
            index: 1,
            start: 2,
            end: 4,
        };
        let (html, _) = render_document(text, &HashMap::new(), &HashMap::new(), Some(&mark));
        assert!(
            html.contains(
                "<div class=\"doc-passage is-matched\" id=\"passage-1\" tabindex=\"-1\">\
                 <p class=\"doc-passage-label\">Matched passage</p>"
            ),
            "{html}"
        );
        let marked_end = html.find("</div>").expect("wrapper closes");
        assert!(html[..marked_end].contains("one body"), "{html}");
        assert!(!html[..marked_end].contains("two body"), "{html}");
        assert!(html[marked_end..].contains("two body"), "{html}");
    }

    #[test]
    fn anchors_fragments_and_link_targets_follow_the_renderer() {
        let text = "# Title\nintro\n## Set Up\n### Set Up\nbody\n```rust\n# Not A Head\n```\n";
        assert_eq!(heading_anchors(text), ["set-up", "set-up-1"]);
        assert_eq!(fragment_anchor(text, "set-up-1"), Some("set-up-1".into()));
        assert_eq!(fragment_anchor(text, "Set Up"), Some("set-up".into()));
        assert_eq!(fragment_anchor(text, "missing"), None);
        assert_eq!(
            inline_link_targets(
                "[a](guide.md#set-up) and `code` and [b](https://x.io) and [c](g.md)"
            ),
            ["guide.md#set-up", "https://x.io", "g.md"]
        );
    }

    #[test]
    fn html_unescape_reverses_the_target_escaping_once() {
        assert_eq!(html_unescape("Q&amp;A.md"), "Q&A.md");
        assert_eq!(html_unescape("x&lt;y&gt;.md"), "x<y>.md");
        assert_eq!(html_escape(&html_unescape("&amp;lt;"), false), "&amp;lt;");
        assert_eq!(html_unescape("plain.md"), "plain.md");
    }
}
