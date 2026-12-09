//! Deterministic critic and Notes-section preservation.

use rusqlite::Connection;

use super::bundle::Bundle;
use super::concept::Concept;
use super::memory::fmt_score;
use super::refs::{extract_file_refs, extract_symbol_refs, file_exists, symbol_exists};
use super::util::ToolError;

/// `^#{1,2}([ \t]+.*)?[ \t\r]*$` — the same-or-higher heading that ends a section.
fn same_or_higher_heading(line: &str) -> bool {
    let Some(rest) = line
        .strip_prefix('#')
        .map(|r| r.strip_prefix('#').unwrap_or(r))
    else {
        return false;
    };
    if rest.trim_end_matches([' ', '\t', '\r']).is_empty() {
        return true;
    }
    rest.starts_with([' ', '\t'])
}

/// Offset of the first same-or-higher heading at/after `start` that sits
/// outside fenced code blocks; `body.len()` when none.
fn section_end(body: &str, start: usize) -> usize {
    let mut fence: Option<char> = None;
    let mut offset = start;
    for line in body[start..].split_inclusive('\n') {
        let stripped = line.trim_start_matches([' ', '\t']);
        let bare = stripped.strip_suffix('\n').unwrap_or(stripped);
        match fence {
            Some(f) if bare.starts_with(&f.to_string().repeat(3)) => fence = None,
            Some(_) => {}
            None if bare.starts_with("```") => fence = Some('`'),
            None if bare.starts_with("~~~") => fence = Some('~'),
            None if same_or_higher_heading(line.strip_suffix('\n').unwrap_or(line)) => {
                return offset;
            }
            None => {}
        }
        offset += line.len();
    }
    body.len()
}

/// `(Notes section, body without Notes)` with bytes intact.
pub fn split_notes(body: &str) -> (String, String) {
    let mut offset = 0usize;
    let mut heading: Option<usize> = None;
    for line in body.split_inclusive('\n') {
        let bare = line.strip_suffix('\n').unwrap_or(line);
        if bare.trim_end_matches([' ', '\t', '\r']) == "## Notes" {
            heading = Some(offset);
            break;
        }
        offset += line.len();
    }
    let Some(start) = heading else {
        return (String::new(), body.to_string());
    };
    let end = section_end(body, offset + "## Notes".len());
    (
        body[start..end].to_string(),
        format!("{}{}", &body[..start], &body[end..]),
    )
}

/// Body with its `## Notes` section removed (bytes intact elsewhere).
fn without_notes(body: &str) -> String {
    split_notes(body).1
}

/// Splice the existing Notes section verbatim into generated content.
pub fn splice_notes(existing_body: &str, generated_body: &str) -> String {
    let (notes, _) = split_notes(existing_body);
    if notes.is_empty() {
        return generated_body.to_string();
    }
    let mut content = without_notes(generated_body);
    if !content.is_empty() && !content.ends_with(['\n', '\r']) {
        content.push('\n');
    }
    format!("{content}{notes}")
}

/// Read an existing concept and splice its Notes into generated content.
pub fn preserved_concept_notes(bundle: &Bundle, concept_id: &str, generated_body: &str) -> String {
    match bundle.read_concept(concept_id) {
        Ok(existing) => splice_notes(&existing.body, generated_body),
        Err(_) => generated_body.to_string(),
    }
}

pub struct CriticResult {
    pub passed: bool,
    pub quality_score: f64,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

pub fn critic_concept(concept: &Concept, conn: &Connection) -> Result<CriticResult, ToolError> {
    critic_concept_opts(concept, conn, None, false)
}

/// Headings the deterministic critic scores for compass and flow concepts.
const COMPASS_SECTION_VOCAB: &[&str] = &[
    "# What Does This Module Do?",
    "# Subsystems",
    "# Common Modification Patterns",
    "# Build-Failure Patterns",
    "# Cross-Module Dependencies",
    "# What Does This Flow Do?",
    "# Call Sequence",
    "# Failure-Prone Steps",
    "# Modules Spanned",
    "# Tribal Knowledge",
];

const WIKI_SECTION_VOCAB: &[&str] = &["## Sources"];

/// `(scored headings, headings for full quality)` for a concept type when no
/// vocabulary is supplied; `None` scores references only.
fn type_section_vocab(concept: &Concept) -> Option<(&'static [&'static str], f64)> {
    if concept.ext("memory_type").is_some() {
        return None;
    }
    let kind = concept.type_.as_str();
    if kind.starts_with("Compass") || kind == "Task-Result" {
        return Some((COMPASS_SECTION_VOCAB, 5.0));
    }
    kind.starts_with("Wiki-")
        .then_some((WIKI_SECTION_VOCAB, 1.0))
}

/// `critic_concept` with the task-queue knobs: `section_vocab` replaces the
/// scored headings; `include_notes` also checks the `## Notes` section (task
/// results are promoted raw, unlike spliced regeneration bodies).
pub fn critic_concept_opts(
    concept: &Concept,
    conn: &Connection,
    section_vocab: Option<&[&str]>,
    include_notes: bool,
) -> Result<CriticResult, ToolError> {
    let body = if include_notes {
        concept.body.clone()
    } else {
        without_notes(&concept.body)
    };
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let file_refs = extract_file_refs(&body);
    for r in &file_refs {
        if !file_exists(conn, r).map_err(|e| ToolError(e.to_string()))? {
            errors.push(format!("Hallucinated/unresolved file path: {r}"));
        }
    }
    let symbol_refs = extract_symbol_refs(&body);
    for s in &symbol_refs {
        if !symbol_exists(conn, s).map_err(|e| ToolError(e.to_string()))? {
            warnings.push(format!("Unknown symbol reference: {s}"));
        }
    }
    if let Some(w) = prose_heavy_warning(&body, file_refs.len() + symbol_refs.len()) {
        warnings.push(w);
    }
    let (vocab, total) = match section_vocab {
        Some(vocab) => (vocab, vocab.len().max(1) as f64),
        None => type_section_vocab(concept).unwrap_or((&[] as &[&str], 1.0)),
    };
    let missing: Vec<&str> = vocab
        .iter()
        .copied()
        .filter(|h| !body.contains(*h))
        .collect();
    // Without required headings the quality term is vacuous: the refs decide.
    let quality = if vocab.is_empty() {
        1.0
    } else {
        ((vocab.len() - missing.len()) as f64 / total).min(1.0)
    };
    let threshold = if warnings.is_empty() { 0.5 } else { 0.7 };
    if quality < threshold {
        errors.push(format!(
            "Missing required section(s): {}",
            missing.join(", ")
        ));
    }
    Ok(CriticResult {
        passed: errors.is_empty() && quality >= threshold,
        quality_score: quality,
        errors,
        warnings,
    })
}

fn prose_heavy_warning(body: &str, verified_ref_count: usize) -> Option<String> {
    let prose_only: String = body
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    let prose_chars: usize = prose_only
        .split('`')
        .enumerate()
        .filter(|(i, _)| i % 2 == 0)
        .map(|(_, s)| s.chars().count())
        .sum();
    if prose_chars > 400 && verified_ref_count < 2 {
        return Some(format!(
            "Prose-heavy draft with few verifiable references ({verified_ref_count} backtick ref(s), \
             {prose_chars} chars of prose): deterministic critic cannot verify un-cited claims"
        ));
    }
    None
}

pub(super) fn critic_verdict_block(result: &CriticResult) -> String {
    let json_str = |items: &[String]| -> String {
        items
            .iter()
            .map(|e| serde_json::to_string(e).unwrap_or_default())
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!(
        "```cairn-critic\n{{\n  \"passed\": {},\n  \"quality_score\": {},\n  \"errors\": [{}],\n  \"warnings\": [{}]\n}}\n```",
        result.passed,
        fmt_score(result.quality_score),
        json_str(&result.errors),
        json_str(&result.warnings),
    )
}
