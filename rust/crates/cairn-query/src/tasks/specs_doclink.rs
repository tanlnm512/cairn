//! Task output specs and doc-link result parsing.

use std::collections::HashSet;

use yaml_rust2::Yaml;
use yaml_rust2::yaml::Hash;

use crate::tools_km::{self, Bundle, normalize_doc_id};

use super::record::ys;

pub(super) use crate::tools_km::hash_str;
pub use crate::tools_km::normalize_relationships;

const DOC_LINK_LINE_SPEC: &str = "<concept_id> <relation> <related_id>";
const RELATION_CHOICES: &str = "relates-to | supersedes | superseded-by | references";
const DOC_LINK_OUTPUT_SPEC: &str = concat!(
    "Propose relationships between the isolated documents in facts.members. ",
    "Read each member document first. Output ONLY proposed-edge lines, one ",
    "per line, in this exact format:\n",
    "<concept_id> <relation> <related_id>\n",
    "where <relation> is one of: relates-to | supersedes | superseded-by | references. ",
    "<concept_id> and <related_id> must be existing knowledge document ids ",
    "(facts.members lists them). No prose, no code fences, no extra ",
    "formatting.",
);

pub fn output_spec(task_kind: &str, facts: &Hash) -> String {
    let specs: &[(&str, &str)] = &[
        (
            "compass-synthesize",
            "Write a 25-35 line compass file with exactly these 5 sections:\n# What Does This Module Do? / # Common Modification Patterns / # Build-Failure Patterns / # Cross-Module Dependencies / # Tribal Knowledge\nOnly reference files/symbols listed in the facts. Use backticks for code.",
        ),
        (
            "compass-revise",
            "The previous draft had factual errors (listed in facts.errors). Rewrite the compass file fixing ONLY those errors; keep correct content. Same 5-section format. Only reference files/symbols from facts.key_files.",
        ),
        (
            "flow-synthesize",
            "Write a business flow compass file with exactly these 5 sections:\n# What Does This Flow Do? / # Call Sequence / # Failure-Prone Steps / # Modules Spanned / # Tribal Knowledge\nUse the traced call chain in facts.chain as the call sequence. Only reference files/symbols listed in the facts (chain_raw file paths). Use backticks for code. Note branch points and terminal calls from facts.",
        ),
        (
            "flow-revise",
            "The previous flow draft had factual errors (listed in facts.errors). Rewrite fixing ONLY those errors; keep correct content. Same 5-section flow format. Only reference files/symbols from facts.chain_raw.",
        ),
        (
            "wiki",
            "Write an architectural wiki article in markdown. Only reference graph-verified symbols.",
        ),
        (
            "wiki-page",
            "Write an architectural wiki article in markdown for the page described in the facts. Only reference files/symbols from the facts (the seeds); never reference anything outside the graph. Use backticks for code. End the article with a `## Sources` footer listing the files you cited.",
        ),
        (
            "wiki-page-revise",
            "The previous wiki draft had factual errors (listed in facts.errors). Rewrite the article fixing ONLY those errors; keep correct content. Only reference files/symbols from the facts seeds; never reference anything outside the graph. End with a `## Sources` footer.",
        ),
        (
            "wiki-page-enrich",
            "Write ONLY new markdown sections to append to the existing wiki page described in the facts; do not repeat existing sections. Only reference files/symbols from the facts (the seeds); never reference anything outside the graph. Use backticks for code. End with a `## Sources` footer listing the files you cited.",
        ),
        (
            "wiki-page-enrich-revise",
            "The previous enrichment draft had factual errors (listed in facts.errors). Rewrite ONLY the new sections to append, fixing ONLY those errors; keep correct content. Only reference files/symbols from the facts seeds; never reference anything outside the graph. End with a `## Sources` footer.",
        ),
        (
            "wiki-catalog",
            "Refine the deterministic wiki outline provided in the facts: you may reorder, retitle, or merge entries, but every entry must name a module that exists in the graph. Output the refined outline as JSON with the same fields as the input.",
        ),
        (
            "wiki-catalog-revise",
            "The previous catalog refinement had factual errors (listed in facts.errors). Fix ONLY those errors; keep valid entries. Every entry must still name a module that exists in the graph. Output the corrected JSON outline.",
        ),
        (
            "memory-critic",
            "For each draft memory in facts, judge accuracy/usefulness/specificity/non-redundancy. Output one JSON line per memory: {title, keep: bool, score: 0-1, reason}.",
        ),
        (
            "memory-extract",
            "From the session transcript in facts.transcript, extract candidate memories. Output one JSON line per candidate: {type: decision|pattern|mistake|workaround, title, body, confidence}.",
        ),
        ("doc-link", DOC_LINK_OUTPUT_SPEC),
    ];
    let mut spec = specs
        .iter()
        .find(|(kind, _)| *kind == task_kind)
        .map(|(_, s)| (*s).to_string());
    if spec.is_none() {
        spec = Some(if task_kind.starts_with("wiki-page") {
            specs
                .iter()
                .find(|(kind, _)| *kind == "wiki-page")
                .map(|(_, s)| (*s).to_string())
                .unwrap_or_default()
        } else {
            "Process per the cairn skill.".into()
        });
    }
    let mut spec = spec.unwrap_or_default();
    if task_kind.starts_with("wiki-page")
        && facts
            .get(&ys("diagrams"))
            .is_some_and(|v| !matches!(v, Yaml::Null | Yaml::Boolean(false)))
    {
        spec.push_str("\nInclude Mermaid fenced code blocks for the key structures you describe.");
    }
    spec
}

/// Parse one edge per result line; returns (edges, errors).
pub fn parse_doc_link_result(result: &str) -> (Vec<(String, String, String)>, Vec<String>) {
    let mut edges = Vec::new();
    let mut errors = Vec::new();
    for raw in result.lines() {
        let mut line = raw.trim().to_string();
        if line.is_empty() || line.starts_with('#') || line.starts_with("```") {
            continue;
        }
        if let Some(stripped) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            line = stripped.trim().to_string();
        }
        let parts: Vec<String> = line
            .split_whitespace()
            .map(|p| p.trim_matches('`').to_string())
            .collect();
        if parts.len() != 3 {
            errors.push(format!(
                "malformed edge line: '{}' (expected: {DOC_LINK_LINE_SPEC})",
                raw.trim()
            ));
            continue;
        }
        let (src, relation, dst) = (parts[0].clone(), parts[1].clone(), parts[2].clone());
        if !matches!(
            relation.as_str(),
            "relates-to" | "supersedes" | "superseded-by" | "references"
        ) {
            errors.push(format!(
                "invalid relation '{relation}' in line '{}' (expected one of: {RELATION_CHOICES})",
                raw.trim()
            ));
            continue;
        }
        edges.push((src, relation, dst));
    }
    (edges, errors)
}

/// Errors for unknown, self, or optional non-member endpoints.
pub fn validate_doc_link_edges(
    bundle: &Bundle,
    proposed: &[(String, String, String)],
    members: Option<&[String]>,
) -> Vec<String> {
    let known: HashSet<String> = tools_km::knowledge_doc_ids(bundle).into_iter().collect();
    let member_ids: Option<HashSet<String>> =
        members.map(|ms| ms.iter().map(|m| normalize_doc_id(bundle, m)).collect());
    let mut errors = Vec::new();
    for (src, relation, dst) in proposed {
        let norm_src = normalize_doc_id(bundle, src);
        let norm_dst = normalize_doc_id(bundle, dst);
        if !known.contains(&norm_src) {
            errors.push(format!("unknown concept_id: '{src}' (edge source)"));
        }
        if !known.contains(&norm_dst) {
            errors.push(format!("unknown concept_id: '{dst}' (edge target)"));
        }
        if let Some(member_ids) = &member_ids {
            for (raw, norm) in [(src, &norm_src), (dst, &norm_dst)] {
                if !member_ids.contains(norm) {
                    errors.push(format!("edge endpoint outside task members: '{raw}'"));
                }
            }
        }
        if norm_src == norm_dst {
            errors.push(format!("self-referential edge: '{src} {relation} {dst}'"));
        }
    }
    errors
}
