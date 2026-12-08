//! Source document parsing: frontmatter, status markers, headings.

use std::sync::OnceLock;

use regex::Regex;
use yaml_rust2::Yaml;
use yaml_rust2::yaml::Hash;

use crate::textfmt::title_bool;

pub(super) fn ys(s: impl Into<String>) -> Yaml {
    Yaml::String(s.into())
}

pub(super) fn ystr(v: Option<&Yaml>) -> Option<String> {
    match v {
        Some(Yaml::String(s)) => Some(s.clone()),
        Some(Yaml::Real(s)) => Some(s.clone()),
        Some(Yaml::Integer(i)) => Some(i.to_string()),
        Some(Yaml::Boolean(b)) => Some(title_bool(*b).into()),
        _ => None,
    }
}

/// Metadata and frontmatter-stripped body of one source document.
#[derive(Debug, Clone, Default)]
pub struct ParsedDoc {
    pub title: Option<String>,
    pub status: Option<String>,
    pub tags: Vec<String>,
    pub description: Option<String>,
    pub body: String,
    pub extensions: Hash,
}

pub(super) struct ParserRegexes {
    bold_status: Regex,
    heading_status: Regex,
    heading_status_bare: Regex,
    pub(super) heading: Regex,
    minimal_pair: Regex,
}

pub(super) fn parser_regexes() -> &'static ParserRegexes {
    static RES: OnceLock<ParserRegexes> = OnceLock::new();
    RES.get_or_init(|| ParserRegexes {
        bold_status: Regex::new(r"^\s{0,3}\*\*\s*Status\s*:\s*\*\*\s*(.*)$").unwrap(),
        heading_status: Regex::new(r"^\s{0,3}#{1,6}\s*Status\s*:\s*(.+)$").unwrap(),
        heading_status_bare: Regex::new(r"^\s{0,3}#{1,6}\s*Status\s*:?$").unwrap(),
        heading: Regex::new(r"^\s{0,3}#{1,6}\s+(.+?)\s*#*\s*$").unwrap(),
        minimal_pair: Regex::new(r"^([A-Za-z][A-Za-z0-9 ._-]*):\s*(.*)$").unwrap(),
    })
}

/// Parse a source document: metadata plus the frontmatter-stripped body.
pub fn parse_source_doc(text: &str) -> ParsedDoc {
    let re = parser_regexes();
    let (block, body) = split_source_frontmatter(text);
    let meta = frontmatter_metadata(block.as_deref(), re);
    let title = as_text(meta.get(&ys("title"))).or_else(|| first_heading(&body, re));
    let status = as_text(meta.get(&ys("status"))).or_else(|| inline_status(&body, re));
    let tags = as_tags(meta.get(&ys("tags")));
    let description = as_text(meta.get(&ys("description")));
    let mut rest = meta;
    for key in ["title", "status", "tags", "description"] {
        rest.remove(&ys(key));
    }
    ParsedDoc {
        title,
        status,
        tags,
        description,
        body,
        extensions: rest,
    }
}

fn split_source_frontmatter(text: &str) -> (Option<String>, String) {
    let lines: Vec<&str> = text.lines().collect();
    if lines.first().is_none_or(|l| l.trim() != "---") {
        return (None, text.to_string());
    }
    for (i, line) in lines.iter().enumerate().skip(1) {
        if line.trim() == "---" {
            let block = lines[1..i].join("\n");
            let body = lines[i + 1..]
                .join("\n")
                .trim_start_matches('\n')
                .to_string();
            return (Some(block), body);
        }
    }
    (None, text.to_string())
}

fn frontmatter_metadata(block: Option<&str>, re: &ParserRegexes) -> Hash {
    let Some(block) = block else {
        return Hash::new();
    };
    match yaml_rust2::YamlLoader::load_from_str(block) {
        Ok(docs) => match docs.into_iter().next() {
            Some(Yaml::Hash(hash)) => hash,
            _ => Hash::new(),
        },
        Err(_) => minimal_frontmatter(block, re),
    }
}

/// Recover clean `key: value` pairs (any key) from malformed YAML.
fn minimal_frontmatter(block: &str, re: &ParserRegexes) -> Hash {
    let mut meta = Hash::new();
    for raw_line in block.lines() {
        let Some(caps) = re.minimal_pair.captures(raw_line.trim()) else {
            continue;
        };
        let key = caps.get(1).unwrap().as_str().to_string();
        let mut value = caps.get(2).unwrap().as_str().trim().to_string();
        if value.is_empty() {
            continue;
        }
        let first = value.chars().next().unwrap_or_default();
        if first == '"' || first == '\'' {
            if value.chars().count() < 2 || !value.ends_with(first) {
                continue;
            }
            value = value[1..value.len() - 1].trim().to_string();
        } else if first == '[' || first == '{' {
            let closer = if first == '[' { ']' } else { '}' };
            if !value.ends_with(closer) {
                continue;
            }
        }
        if value.is_empty() {
            continue;
        }
        meta.insert(ys(key), ys(value));
    }
    meta
}

fn as_text(value: Option<&Yaml>) -> Option<String> {
    let text = ystr(value).unwrap_or_default().trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn as_tags(value: Option<&Yaml>) -> Vec<String> {
    let items: Vec<Yaml> = match value {
        Some(Yaml::String(s)) => {
            let s = s.trim();
            let s = if s.len() >= 2 && s.starts_with('[') && s.ends_with(']') {
                &s[1..s.len() - 1]
            } else {
                s
            };
            return s
                .split(',')
                .map(|i| i.trim().to_string())
                .filter(|i| !i.is_empty())
                .collect();
        }
        Some(Yaml::Array(items)) => items.clone(),
        _ => return Vec::new(),
    };
    items
        .iter()
        .filter_map(|i| ystr(Some(i)))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Body lines outside ``` / ~~~ fences.
pub(super) fn unfenced_lines(body: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut fence = "";
    for line in body.lines() {
        let stripped = line.trim();
        if !fence.is_empty() {
            if stripped.starts_with(fence) {
                fence = "";
            }
            continue;
        }
        if stripped.starts_with("```") || stripped.starts_with("~~~") {
            fence = &stripped[..3];
            continue;
        }
        lines.push(line);
    }
    lines
}

pub(super) fn marker_value(re: &ParserRegexes, line: &str) -> Option<String> {
    if let Some(caps) = re.bold_status.captures(line) {
        return Some(caps.get(1).unwrap().as_str().trim().to_string());
    }
    if let Some(caps) = re.heading_status.captures(line) {
        return Some(caps.get(1).unwrap().as_str().trim().to_string());
    }
    if re.heading_status_bare.is_match(line) {
        return Some(String::new());
    }
    None
}

fn inline_status(body: &str, re: &ParserRegexes) -> Option<String> {
    let lines = unfenced_lines(body);
    for (i, line) in lines.iter().enumerate() {
        let Some(value) = marker_value(re, line) else {
            continue;
        };
        if !value.is_empty() {
            return Some(value);
        }
        // Bare marker: the value may sit on the next line, but a following
        // heading or marker ends the field instead of being captured.
        for follower in &lines[i + 1..] {
            let follower = follower.trim();
            if follower.is_empty() {
                continue;
            }
            if re.heading.is_match(follower) || marker_value(re, follower).is_some() {
                break;
            }
            return Some(follower.to_string());
        }
        return None;
    }
    None
}

fn first_heading(body: &str, re: &ParserRegexes) -> Option<String> {
    for line in unfenced_lines(body) {
        if let Some(caps) = re.heading.captures(line) {
            return Some(caps.get(1).unwrap().as_str().trim().to_string());
        }
    }
    None
}
