//! What the fields and the text of one entry name, before anything is looked up.

use std::collections::HashSet;

use yaml_rust2::Yaml;

use crate::tools_km::{Concept, FILE_EXTENSIONS, entry_kind, normalize_relationships};

const UNREVIEWED_PREFIXES: &[&str] = &["memory/drafts/", "memory/pending/"];
/// Bounded, so that a long run of unclosed links is parsed in linear time.
const LINK_GROUP_BYTES: usize = 2048;

/// Where an entry names something; the variants are in the order that decides a link's origin.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Source {
    /// An item of `relates_to`; `accepted` for one of kind `inferred`.
    RelatesTo {
        relation: String,
        accepted: bool,
    },
    Revision {
        relation: &'static str,
    },
    Step {
        file: Option<String>,
        qualified: Option<String>,
    },
    Resource(Named),
    MarkdownLink,
    EntryId,
    Path,
    CodeName,
}

/// What the text of a `resource` field names.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Named {
    /// A file or a folder.
    Path,
    Symbol,
    SymbolIn(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Mention {
    pub source: Source,
    pub text: String,
}

impl Source {
    pub fn relation(&self) -> &str {
        match self {
            Source::RelatesTo { relation, .. } => relation,
            Source::Revision { relation } => relation,
            _ => "references",
        }
    }

    /// The origin of a link as it is stored and shown.
    pub fn origin(&self) -> &'static str {
        match self {
            Source::RelatesTo { accepted: true, .. } => "accepted",
            Source::RelatesTo { .. } => "declared",
            Source::Revision { .. } => "revision",
            Source::Step { .. } => "step",
            Source::Resource(_) => "resource",
            Source::MarkdownLink => "markdown link",
            Source::EntryId => "entry id",
            Source::Path => "path",
            Source::CodeName => "code name",
        }
    }
}

/// Everything the entry `id` names, in the order of precedence, each once.
pub fn mentions(id: &str, concept: &Concept) -> Vec<Mention> {
    let mut all = declared(concept);
    all.extend(revisions(concept));
    all.extend(steps(concept));
    all.extend(resource(concept));
    all.extend(in_body(&concept.body));
    let mut seen = HashSet::new();
    all.retain(|mention| !names_itself(id, mention) && seen.insert(mention.clone()));
    all
}

/// The file an entry was imported from.
pub fn source_file(concept: &Concept) -> Option<&str> {
    let source = concept.ext_str("doc_source")?;
    if source == "imported" {
        return concept.resource.as_deref().map(str::trim);
    }
    path(source).map(|_| source)
}

fn mention(source: Source, text: &str) -> Option<Mention> {
    let text = text.trim();
    (!text.is_empty()).then(|| Mention {
        source,
        text: text.to_string(),
    })
}

fn names_itself(id: &str, mention: &Mention) -> bool {
    matches!(
        mention.source,
        Source::RelatesTo { .. } | Source::Revision { .. } | Source::EntryId
    ) && mention.text.strip_suffix(".md").unwrap_or(&mention.text) == id
}

fn declared(concept: &Concept) -> Vec<Mention> {
    // A single mapping is a list of one, as when a link is accepted.
    let written = match concept.ext("relates_to") {
        Some(single @ Yaml::Hash(_)) => Some(Yaml::Array(vec![single.clone()])),
        other => other.cloned(),
    };
    let mut links: Vec<Mention> = normalize_relationships(written.as_ref())
        .iter()
        .filter_map(|link| {
            let relation = link["relation"]
                .as_str()
                .filter(|relation| !relation.is_empty())
                .unwrap_or("relates-to");
            let source = Source::RelatesTo {
                relation: relation.to_string(),
                accepted: link["kind"].as_str() == Some("inferred"),
            };
            mention(source, link["concept_id"].as_str()?)
        })
        .collect();
    links.sort_by_key(|link| matches!(link.source, Source::RelatesTo { accepted: true, .. }));
    links
}

fn revisions(concept: &Concept) -> impl Iterator<Item = Mention> {
    [
        ("memory_supersedes", "supersedes"),
        ("memory_superseded_by", "superseded-by"),
    ]
    .into_iter()
    .flat_map(|(field, relation)| {
        let ids = match concept.ext(field) {
            Some(Yaml::Array(items)) => items.as_slice(),
            Some(single) => std::slice::from_ref(single),
            None => &[],
        };
        ids.iter()
            .filter_map(Yaml::as_str)
            .filter_map(move |id| mention(Source::Revision { relation }, id))
    })
}

fn steps(concept: &Concept) -> impl Iterator<Item = Mention> {
    ["path_steps", "steps"]
        .into_iter()
        .filter_map(|field| concept.ext(field)?.as_vec())
        .flatten()
        .filter_map(|step| {
            let field = |key: &str| {
                let value = step[key].as_str().map(str::trim);
                value.filter(|value| !value.is_empty()).map(str::to_string)
            };
            let source = Source::Step {
                file: field("file"),
                qualified: field("qualified"),
            };
            mention(source, without_call(step["symbol"].as_str()?.trim()))
        })
}

fn resource(concept: &Concept) -> Option<Mention> {
    let text = concept.resource.as_deref()?.trim();
    if is_address(text) || source_file(concept) == Some(text) {
        return None;
    }
    if let Some((name, file)) = text.rsplit_once('#') {
        let file = path(file)?.to_string();
        return mention(Source::Resource(Named::SymbolIn(file)), code_name(name)?);
    }
    match path(text) {
        Some(path) => mention(Source::Resource(Named::Path), path),
        None => mention(Source::Resource(Named::Symbol), code_name(text)?),
    }
}

fn in_body(body: &str) -> Vec<Mention> {
    let mut targets = Vec::new();
    let mut spans = Vec::new();
    let mut ids = Vec::new();
    for paragraph in paragraphs(body) {
        let (prose, code) = split_code(&paragraph);
        let prose = take_links(&prose, &mut targets);
        ids.extend(entry_ids(&prose).map(str::to_string));
        ids.extend(
            code.iter()
                .flat_map(|span| entry_ids(span).map(str::to_string)),
        );
        spans.extend(code);
    }
    let links = targets
        .iter()
        .filter(|target| !is_address(target) && !target.starts_with('#'))
        .filter_map(|target| mention(Source::MarkdownLink, target));
    let ids = ids.iter().filter_map(|id| mention(Source::EntryId, id));
    let paths = spans
        .iter()
        .filter(|span| entry_ids(span).next().is_none())
        .filter_map(|span| mention(Source::Path, path(span)?));
    let names = spans
        .iter()
        .filter(|span| path(span).is_none() && !is_shell_word(span))
        .filter_map(|span| mention(Source::CodeName, code_name(span)?));
    links.chain(ids).chain(paths).chain(names).collect()
}

/// The paragraphs outside fenced code blocks; a code span does not cross their borders.
fn paragraphs(body: &str) -> Vec<String> {
    let mut done = Vec::new();
    let mut current = String::new();
    let mut fence = None;
    for line in body.lines() {
        match (fence, fence_marker(line)) {
            (Some((open, length)), Some((mark, run, rest)))
                if mark == open && run >= length && rest.trim().is_empty() =>
            {
                fence = None;
            }
            (Some(_), _) => {}
            (None, Some((mark, run, rest))) if mark == '~' || !rest.contains('`') => {
                fence = Some((mark, run));
                done.push(std::mem::take(&mut current));
            }
            (None, _) if line.trim().is_empty() => done.push(std::mem::take(&mut current)),
            (None, _) => {
                current.push_str(line);
                current.push('\n');
            }
        }
    }
    done.push(current);
    done
}

/// The character, length and remainder of a line that can open or close a fence.
fn fence_marker(line: &str) -> Option<(char, usize, &str)> {
    let mut text = line.trim_start_matches([' ', '\t', '>']);
    let unnumbered = text.trim_start_matches(|c: char| c.is_ascii_digit());
    let marked = if unnumbered.len() < text.len() {
        unnumbered.strip_prefix(['.', ')'])
    } else {
        text.strip_prefix(['-', '*', '+'])
    };
    if let Some(item) = marked.and_then(|rest| rest.strip_prefix(' ')) {
        text = item.trim_start();
    }
    let mark = text.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let rest = text.trim_start_matches(mark);
    let run = text.len() - rest.len();
    (run >= 3).then_some((mark, run, rest))
}

/// The text with its code spans blanked, and the spans.
fn split_code(text: &str) -> (String, Vec<String>) {
    let mut prose = String::new();
    let mut spans = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(['`', '\\']) {
        prose.push_str(&rest[..at]);
        rest = &rest[at..];
        if let Some(escaped) = rest.strip_prefix('\\') {
            let length = 1 + escaped.chars().next().map_or(0, char::len_utf8);
            prose.push_str(&rest[..length]);
            rest = &rest[length..];
            continue;
        }
        let ticks = backtick_run(rest);
        let after = &rest[ticks..];
        match closing_backticks(after, ticks) {
            Some(end) => {
                spans.push(after[..end].replace('\n', " ").trim().to_string());
                prose.push(' ');
                rest = &after[end + ticks..];
            }
            None => {
                prose.push_str(&rest[..ticks]);
                rest = after;
            }
        }
    }
    prose.push_str(rest);
    (prose, spans)
}

fn backtick_run(text: &str) -> usize {
    text.len() - text.trim_start_matches('`').len()
}

fn closing_backticks(text: &str, ticks: usize) -> Option<usize> {
    let mut from = 0;
    while let Some(at) = text[from..].find('`') {
        let start = from + at;
        let run = backtick_run(&text[start..]);
        if run == ticks {
            return Some(start);
        }
        from = start + run;
    }
    None
}

/// Collect the link targets and return the text without them, so that none is read as an id too.
fn take_links(prose: &str, targets: &mut Vec<String>) -> String {
    let mut text = String::new();
    for line in prose.lines() {
        match reference_target(line) {
            Some(target) => targets.push(target.to_string()),
            None => {
                text.push_str(line);
                text.push('\n');
            }
        }
    }
    let mut kept = String::new();
    let mut open_images = Vec::new();
    let mut previous = ' ';
    let mut at = 0;
    while let Some(c) = text[at..].chars().next() {
        at += c.len_utf8();
        kept.push(c);
        match c {
            '\\' => {
                if let Some(escaped) = text[at..].chars().next() {
                    at += escaped.len_utf8();
                    kept.push(escaped);
                }
            }
            '[' => open_images.push(previous == '!'),
            ']' => {
                if let Some(image) = open_images.pop()
                    && let Some((target, length)) = inline_target(&text[at..])
                {
                    if !image {
                        targets.push(target.to_string());
                    }
                    at += length;
                    kept.push(' ');
                }
            }
            _ => {}
        }
        previous = c;
    }
    kept
}

/// The destination of `(target "title")` and the length of the whole group.
fn inline_target(text: &str) -> Option<(&str, usize)> {
    let inner = text.strip_prefix('(')?;
    let mut depth = 0usize;
    let window = &inner.as_bytes()[..inner.len().min(LINK_GROUP_BYTES)];
    if !window.contains(&b')') {
        return None;
    }
    let end = window.iter().enumerate().find_map(|(at, byte)| {
        match byte {
            b'(' => depth += 1,
            b')' if depth == 0 => return Some(at),
            b')' => depth -= 1,
            _ => {}
        }
        None
    })?;
    Some((destination(&inner[..end]).0, end + 2))
}

/// The destination at the start of a group, and what follows it.
fn destination(group: &str) -> (&str, &str) {
    let group = group.trim_start();
    match group.strip_prefix('<') {
        Some(angled) => angled.split_once('>').unwrap_or((angled, "")),
        None => group.split_once(char::is_whitespace).unwrap_or((group, "")),
    }
}

/// The destination of a `[label]: target` line.
fn reference_target(line: &str) -> Option<&str> {
    let (label, definition) = line.trim_start().strip_prefix('[')?.split_once("]:")?;
    if label.is_empty() || label.starts_with('^') || label.contains(['[', ']']) {
        return None;
    }
    let (target, rest) = destination(definition.trim());
    let title = rest.trim_start_matches('>').trim_start();
    (title.is_empty() || title.starts_with(['"', '\'', '('])).then_some(target)
}

fn is_address(text: &str) -> bool {
    text.contains("://") || text.starts_with("//") || text.starts_with("mailto:")
}

fn entry_ids(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || "_-./".contains(c)))
        .filter_map(entry_id)
}

fn entry_id(word: &str) -> Option<&str> {
    let word = word.trim_end_matches(['.', '/', '-']);
    let id = word.strip_suffix(".md").unwrap_or(word);
    let parts: Vec<&str> = id.split('/').collect();
    let has_file_ending = parts
        .last()
        .and_then(|name| name.rsplit_once('.'))
        .is_some_and(|(_, ending)| ending.starts_with(char::is_alphabetic));
    let prefixed =
        entry_kind(id).is_some() || UNREVIEWED_PREFIXES.iter().any(|p| id.starts_with(p));
    let too_short = id.starts_with("knowledge/") && parts.len() < 3;
    let complete = !parts.iter().any(|part| part.is_empty());
    (prefixed && complete && !too_short && !has_file_ending).then_some(id)
}

/// The path a text names, without `./`, a line or line range and a closing `/`.
fn path(text: &str) -> Option<&str> {
    if is_address(text) {
        return None;
    }
    let mut path = text;
    while let Some(rest) = path.strip_prefix("./") {
        path = rest;
    }
    if let Some((file, lines)) = path.rsplit_once(':')
        && is_line_range(lines)
    {
        path = file;
    }
    let is_path = path.contains('/') || FILE_EXTENSIONS.iter().any(|e| path.ends_with(e));
    let path = path.trim_end_matches('/');
    (is_path && !path.is_empty()).then_some(path)
}

fn is_line_range(text: &str) -> bool {
    let (from, to) = text.split_once('-').unwrap_or((text, text));
    [from, to]
        .iter()
        .all(|line| !line.is_empty() && line.bytes().all(|b| b.is_ascii_digit()))
}

/// `Name`, `name()`, `Type.method` or `Type::method`, without the call brackets.
fn code_name(text: &str) -> Option<&str> {
    let name = without_call(text);
    let is_part = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '$')
    };
    name.split("::")
        .flat_map(|part| part.split('.'))
        .all(is_part)
        .then_some(name)
}

fn without_call(text: &str) -> &str {
    text.strip_suffix("()").unwrap_or(text)
}

/// A lone lower-case word is mostly a shell word, not the name of a symbol.
fn is_shell_word(text: &str) -> bool {
    text.chars().all(|c| c.is_lowercase() || c.is_numeric())
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: &str = "knowledge/spec/own";

    fn named(frontmatter: &str, body: &str) -> Vec<(&'static str, String)> {
        let text = format!("---\ntype: T\n{frontmatter}---\n\n{body}\n");
        mentions(OWN, &Concept::from_text(&text, OWN.to_string()))
            .into_iter()
            .map(|mention| (mention.source.origin(), mention.text))
            .collect()
    }

    fn rows(expected: &[(&'static str, &str)]) -> Vec<(&'static str, String)> {
        expected
            .iter()
            .map(|(origin, text)| (*origin, text.to_string()))
            .collect()
    }

    #[test]
    fn mentions_come_in_the_order_that_decides_the_origin() {
        let frontmatter = "relates_to:\n\
             - {concept_id: knowledge/spec/a, kind: inferred}\n\
             - docs/b.md\n\
             - knowledge/spec/own\n\
             memory_superseded_by: memory/tribal/new\n\
             memory_supersedes: [memory/tribal/old]\n\
             steps:\n- {symbol: refund(), file: shop/pay.py}\n\
             resource: OrderBook.cancel\n";
        let body = "`Order::close` in `shop/pay.py:10-20`, see knowledge/spec/a and \
                    [b](b.md \"B\"). Not knowledge/spec/own.";

        assert_eq!(
            named(frontmatter, body),
            rows(&[
                ("declared", "docs/b.md"),
                ("accepted", "knowledge/spec/a"),
                ("revision", "memory/tribal/old"),
                ("revision", "memory/tribal/new"),
                ("step", "refund"),
                ("resource", "OrderBook.cancel"),
                ("markdown link", "b.md"),
                ("entry id", "knowledge/spec/a"),
                ("path", "shop/pay.py"),
                ("code name", "Order::close"),
            ])
        );
    }

    #[test]
    fn fenced_blocks_images_addresses_and_links_in_code_name_nothing() {
        let body = "````text\n```\n`Fenced` knowledge/spec/a [x](x.md)\n````\n\
                    - ~~~\n  `AlsoFenced`\n  ~~~\n\
                    ![shot](knowledge/spec/a) <https://h/knowledge/spec/a> [w](https://h/x.md) \
                    [m](mailto:a@b.c) [top](#part) `` [c](c.md) ``\n\n\
                    A stray ` tick.\n\n`Kept` [![i](i.png)](<my doc.md>)\n\n[ref]: ../r.md";

        assert_eq!(
            named("", body),
            rows(&[
                ("markdown link", "my doc.md"),
                ("markdown link", "../r.md"),
                ("code name", "Kept"),
            ])
        );
    }

    #[test]
    fn a_hostile_line_is_read_without_a_crash() {
        let long = "é".repeat(1200);
        let overlong = format!("[a]({long}.md)");
        let cases: [(&str, &[(&str, &str)]); 8] = [
            ("[cmd]: <<EOF", &[("markdown link", "<EOF")]),
            ("[é]: <<é", &[("markdown link", "<é")]),
            ("[x]: <ü.md> 'ü'", &[("markdown link", "ü.md")]),
            ("[x]: <", &[]),
            ("[x]:", &[]),
            ("[a](é \\é `é", &[]),
            ("[a](ü(1).md \"ü\")", &[("markdown link", "ü(1).md")]),
            (&overlong, &[]),
        ];
        for (body, expected) in cases {
            assert_eq!(named("", body), rows(expected), "{body}");
        }
    }

    #[test]
    fn an_entry_id_is_a_whole_word_with_an_entry_prefix() {
        let body = "(knowledge/spec/a.md), `memory/drafts/d`: compass/promoted-p-1. \
                    wiki/documents/x/y. Not knowledge/spec, docs/knowledge/spec/b, \
                    ./knowledge/spec/c, compass/shop, terms/t or knowledge/spec/d.yaml.";

        assert_eq!(
            named("", body),
            rows(&[
                ("entry id", "knowledge/spec/a"),
                ("entry id", "compass/promoted-p-1"),
                ("entry id", "wiki/documents/x/y"),
                ("entry id", "memory/drafts/d"),
            ])
        );
    }

    #[test]
    fn backticks_name_paths_and_code_but_no_lone_lower_case_word() {
        let body = "`./tools.rs:120` `src/cairn/` `done` `v2` `embed()` `a.embed` \
                    `release_stock` `Index` `two words` `f(x)`";

        assert_eq!(
            named("", body),
            rows(&[
                ("path", "tools.rs"),
                ("path", "src/cairn"),
                ("code name", "embed"),
                ("code name", "a.embed"),
                ("code name", "release_stock"),
                ("code name", "Index"),
            ])
        );
    }

    #[test]
    fn resource_is_a_path_or_a_name_and_never_the_own_source_file() {
        let of = |frontmatter: &str| {
            let text = format!("---\ntype: T\n{frontmatter}---\n");
            mentions(OWN, &Concept::from_text(&text, OWN.to_string()))
                .into_iter()
                .map(|mention| (mention.source, mention.text))
                .collect::<Vec<_>>()
        };
        let one = |named: Named, text: &str| vec![(Source::Resource(named), text.to_string())];

        assert_eq!(of("resource: src/a.py\n"), one(Named::Path, "src/a.py"));
        assert_eq!(of("resource: embed\n"), one(Named::Symbol, "embed"));
        assert_eq!(
            of("resource: run()#src/a.py\n"),
            one(Named::SymbolIn("src/a.py".to_string()), "run")
        );
        for nothing in [
            "resource: https://h/a.py\n",
            "resource: SHOP-12\n",
            "doc_source: imported\nresource: docs/a.md\n",
            "doc_source: /w/a.md\nresource: /w/a.md\n",
        ] {
            assert_eq!(of(nothing), [], "{nothing}");
        }
    }
}
