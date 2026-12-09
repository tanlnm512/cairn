//! Document classification and the draft gate.

use std::collections::HashSet;

use regex::Regex;

use super::config::IngestConfig;
use super::parse::ParsedDoc;

const DRAFT_STATUSES: [&str; 3] = ["draft", "proposed", "review"];
pub(super) const DECISION_DIR_TOKENS: [&str; 4] = ["decisions", "decision", "adr", "adrs"];

/// doc_type, doc_status, extra tags, and skip reason for one source document.
#[derive(Debug, Clone)]
pub struct Classification {
    pub doc_type: String,
    pub doc_status: String,
    pub extra_tags: Vec<String>,
    pub skip_reason: Option<String>,
}

/// Map a source status string onto an OKF `doc_status` value.
fn map_doc_status(raw: Option<&str>) -> String {
    let status = raw.unwrap_or_default().trim().to_lowercase();
    let head = status
        .split(|c: char| !c.is_ascii_alphanumeric())
        .next()
        .unwrap_or("");
    match head {
        "superseded" => "superseded".to_string(),
        "deprecated" | "archived" => "archived".to_string(),
        _ => "active".to_string(),
    }
}

/// fnmatch-style shell pattern match (the `fnmatch` subset SKIP_LIST uses).
pub(super) fn fnmatch_name(name: &str, pattern: &str) -> bool {
    let mut re = String::from("(?s)^");
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' => re.push_str(".*"),
            '?' => re.push('.'),
            '[' => {
                let mut class = String::from("[");
                let mut first = true;
                for c in chars.by_ref() {
                    if c == ']' && !first {
                        break;
                    }
                    first = false;
                    if c == '!' && class.len() == 1 {
                        class.push('^');
                    } else {
                        class.push(c);
                    }
                }
                class.push(']');
                re.push_str(&class);
            }
            other => re.push_str(&regex::escape(&other.to_string())),
        }
    }
    re.push('$');
    Regex::new(&re).is_ok_and(|r| r.is_match(name))
}

pub(super) fn tokens(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_ascii_lowercase() && !c.is_ascii_digit())
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}

fn normalized(text: &str) -> String {
    tokens(text).join(" ")
}

/// Classify a document and return its draft-gate disposition.
pub fn classify_doc(
    parsed: &ParsedDoc,
    relpath: &str,
    include_drafts: bool,
    rules: &IngestConfig,
) -> Classification {
    // (doc_type, extra_tags, kind_tokens, phrases), checked in order.
    type KindRule = (
        &'static str,
        &'static [&'static str],
        &'static [&'static str],
        &'static [&'static str],
    );
    const KIND_RULES: &[KindRule] = &[
        (
            "decision",
            &[],
            &["adr", "decision", "decisions", "finding", "findings"],
            &[],
        ),
        (
            "spec",
            &[],
            &[
                "feat",
                "feats",
                "spec",
                "specs",
                "specification",
                "specifications",
                "proposal",
                "proposals",
                "design",
                "designs",
                "uc",
                "ucs",
            ],
            &["component spec", "use case"],
        ),
        (
            "workflow",
            &[],
            &["guide", "guides", "runbook", "runbooks", "setup", "setups"],
            &[],
        ),
        (
            "business-rule",
            &[],
            &["convention", "conventions", "standard", "standards"],
            &["code standard", "agent instruction"],
        ),
        (
            "spec",
            &["reference"],
            &["vision", "architecture"],
            &["prior art"],
        ),
    ];

    let mut doc_type = "spec".to_string();
    let mut extra_tags: Vec<String> = Vec::new();
    let matched: Option<(&str, &[&str])> = (|| {
        let title = parsed.title.as_deref()?;
        let title_tokens: HashSet<String> = tokens(title).into_iter().collect();
        let text = format!(" {} ", normalized(title));
        for (keyword, rule_type) in &rules.classification {
            let key = normalized(keyword);
            if !key.is_empty()
                && (title_tokens.contains(&key) || text.contains(&format!(" {key} ")))
            {
                return Some((rule_type.as_str(), &[] as &[&str]));
            }
        }
        for (rule_type, rule_tags, kind_tokens, phrases) in KIND_RULES {
            if kind_tokens.iter().any(|t| title_tokens.contains(*t))
                || phrases.iter().any(|p| normalized(title).contains(p))
            {
                return Some((rule_type, rule_tags));
            }
        }
        None
    })();
    match matched {
        Some((rule_type, rule_tags)) => {
            doc_type = rule_type.to_string();
            extra_tags = rule_tags.iter().map(|t| t.to_string()).collect();
        }
        None => {
            if let Some(relpath_type) = classify_relpath(relpath) {
                doc_type = relpath_type;
            }
        }
    }
    let mut skip_reason = None;
    let status = parsed
        .status
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    if DRAFT_STATUSES.contains(&status.as_str()) {
        if include_drafts {
            extra_tags.push("draft".to_string());
        } else {
            skip_reason = Some(format!("status: {status}"));
        }
    }
    let doc_status = map_doc_status(parsed.status.as_deref());
    Classification {
        doc_type,
        doc_status,
        extra_tags,
        skip_reason,
    }
}

fn classify_relpath(relpath: &str) -> Option<String> {
    let normalized_path = relpath.replace('\\', "/");
    let segments: Vec<&str> = normalized_path
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    if segments.is_empty() {
        return None;
    }
    let mut dir_tokens: HashSet<String> = HashSet::new();
    for segment in &segments[..segments.len() - 1] {
        dir_tokens.extend(tokens(segment));
    }
    if dir_tokens
        .iter()
        .any(|t| DECISION_DIR_TOKENS.contains(&t.as_str()))
    {
        return Some("decision".into());
    }
    let filename = segments[segments.len() - 1];
    let stem = filename
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(filename);
    let digits: String = stem.chars().take_while(|c| c.is_ascii_digit()).collect();
    if (digits.len() == 3 || digits.len() == 4) && stem[digits.len()..].starts_with('-') {
        return Some("decision".into());
    }
    let name_tokens: HashSet<String> = tokens(stem).into_iter().collect();
    if name_tokens.contains("adr") {
        return Some("decision".into());
    }
    if name_tokens.contains("feat") {
        return Some("spec".into());
    }
    None
}
