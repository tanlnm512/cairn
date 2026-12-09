//! ADR supersede detection across staged and existing documents.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use regex::Regex;
use yaml_rust2::Yaml;
use yaml_rust2::yaml::Hash;

use crate::tools_km::{self, Bundle, doc_type_slug, normalize_doc_id, strip_private_data};

use super::classify::{DECISION_DIR_TOKENS, tokens};
use super::parse::{ParsedDoc, unfenced_lines, ys};
use super::staging::StagedEntry;

fn adr_regexes() -> &'static (Regex, Regex, Regex) {
    static RES: OnceLock<(Regex, Regex, Regex)> = OnceLock::new();
    RES.get_or_init(|| {
        (
            Regex::new(r"(?i)\bsupersedes?\b[\s:]+(?:adr[\s.-]*)?#?(\d{3,4})\b").unwrap(),
            Regex::new(r"(?i)\bsuperseded[\s-]+by\b[\s:]+(?:adr[\s.-]*)?#?(\d{3,4})\b").unwrap(),
            Regex::new(r"^(\d{3,4})-").unwrap(),
        )
    })
}

pub(super) fn dir_of(relpath: &str) -> String {
    let normalized_path = relpath.replace('\\', "/");
    let segments: Vec<&str> = normalized_path
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    segments[..segments.len().saturating_sub(1)].join("/")
}

fn staged_concept_id(entry: &StagedEntry) -> String {
    let doc_type = doc_type_slug(&entry.classification.doc_type);
    let title = strip_private_data(&entry.identity.title);
    tools_km::doc_concept_id(&title, &doc_type, Some(&entry.identity.slug))
}

pub(super) fn staged_slug(concept_id: &str) -> Option<&str> {
    concept_id.rsplit('/').next().filter(|s| !s.is_empty())
}

fn marker_text(parsed: &ParsedDoc) -> String {
    let mut lines: Vec<String> = unfenced_lines(&parsed.body)
        .into_iter()
        .map(str::to_string)
        .collect();
    if let Some(status) = &parsed.status {
        lines.push(status.clone());
    }
    lines.join("\n")
}

pub(super) fn adr_number_from_relpath(relpath: &str) -> Option<String> {
    let normalized_path = relpath.replace('\\', "/");
    let segments: Vec<&str> = normalized_path
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    let filename = segments.last()?;
    let stem = filename
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(filename);
    let number = adr_regexes().2.captures(stem)?.get(1)?.as_str().to_string();
    let parent = &segments[..segments.len() - 1];
    if !parent.is_empty() {
        let mut dir_tokens: HashSet<String> = HashSet::new();
        for segment in parent {
            dir_tokens.extend(tokens(segment));
        }
        if !dir_tokens
            .iter()
            .any(|t| DECISION_DIR_TOKENS.contains(&t.as_str()))
        {
            return None;
        }
    }
    Some(number)
}

fn adr_number(entry: &StagedEntry) -> Option<String> {
    adr_number_from_relpath(&entry.relpath)
}

/// Index existing bundle knowledge docs by `(repo, dir, adr_number) -> concept_id`.
pub(super) fn existing_adr_numbers(bundle: &Bundle) -> HashMap<(String, String, String), String> {
    let mut numbers = HashMap::new();
    if !bundle.root.exists() {
        return numbers;
    }
    for cid in bundle.list_concepts(Some("knowledge/")) {
        let Ok(concept) = bundle.read_concept(&cid) else {
            continue;
        };
        let Some(resource) = concept.resource.as_deref() else {
            continue;
        };
        let Some((repo, relpath)) = resource.split_once('/') else {
            continue;
        };
        if let Some(number) = adr_number_from_relpath(relpath) {
            let norm_id = normalize_doc_id(bundle, &cid);
            numbers
                .entry((repo.to_string(), dir_of(relpath), number))
                .or_insert(norm_id);
        }
    }
    numbers
}

/// Look up an ADR target id by `(repo, dir, number)`, falling back to a unique repo match.
pub(super) fn lookup_adr_number(
    numbers: &HashMap<(String, String, String), String>,
    repo: &str,
    dir: &str,
    target: &str,
) -> Result<Option<String>, Vec<String>> {
    if let Some(id) = numbers.get(&(repo.to_string(), dir.to_string(), target.to_string())) {
        return Ok(Some(id.clone()));
    }
    let mut matches: Vec<String> = numbers
        .iter()
        .filter(|((r, _, n), _)| r == repo && n == target)
        .map(|(_, id)| id.clone())
        .collect();
    matches.sort();
    matches.dedup();
    match matches.len() {
        0 => Ok(None),
        1 => Ok(Some(matches.remove(0))),
        _ => Err(matches),
    }
}

pub(super) fn extract_adr_refs(text: &str) -> Vec<(String, bool)> {
    let (supersedes_re, superseded_by_re, _) = adr_regexes();
    let unfenced = unfenced_lines(text).join("\n");
    let mut refs: Vec<(String, bool)> = Vec::new();
    let mut seen: HashSet<(String, bool)> = HashSet::new();
    for (pattern, forward) in [(supersedes_re, true), (superseded_by_re, false)] {
        for caps in pattern.captures_iter(&unfenced) {
            let target = caps.get(1).unwrap().as_str().to_string();
            if seen.insert((target.clone(), forward)) {
                refs.push((target, forward));
            }
        }
    }
    refs
}

pub(super) fn rel_entry(other: &str, relation: &str) -> Yaml {
    let mut h = Hash::new();
    h.insert(ys("concept_id"), ys(other));
    h.insert(ys("relation"), ys(relation));
    h.insert(ys("kind"), ys("extracted"));
    Yaml::Hash(h)
}

/// Accepted bidirectional supersede entries keyed by (repo, relpath).
pub(super) fn detect_supersede_relationships(
    entries: &[StagedEntry],
    existing_bundle: Option<&Bundle>,
) -> HashMap<(String, String), Vec<Yaml>> {
    let accepted: Vec<&StagedEntry> = entries
        .iter()
        .filter(|e| e.classification.skip_reason.is_none())
        .collect();
    let mut numbers: HashMap<(String, String, String), String> = HashMap::new();
    let mut sorted_accepted = accepted.clone();
    sorted_accepted.sort_by(|a, b| (&a.repo, &a.relpath).cmp(&(&b.repo, &b.relpath)));
    for entry in &sorted_accepted {
        if let Some(number) = adr_number(entry) {
            numbers
                .entry((entry.repo.clone(), dir_of(&entry.relpath), number))
                .or_insert_with(|| staged_concept_id(entry));
        }
    }
    if let Some(bundle) = existing_bundle {
        for (key, cid) in existing_adr_numbers(bundle) {
            numbers.entry(key).or_insert(cid);
        }
    }
    let ids: HashMap<(String, String), String> = accepted
        .iter()
        .map(|e| ((e.repo.clone(), e.relpath.clone()), staged_concept_id(e)))
        .collect();
    let mut keys_by_id: HashMap<String, (String, String)> = HashMap::new();
    let mut sorted_keys: Vec<&(String, String)> = ids.keys().collect();
    sorted_keys.sort();
    for key in sorted_keys {
        keys_by_id
            .entry(ids.get(key).cloned().unwrap_or_default())
            .or_insert_with(|| key.clone());
    }
    let mut edges: HashSet<(String, String)> = HashSet::new();
    for entry in &accepted {
        let Some(doc_id) = ids.get(&(entry.repo.clone(), entry.relpath.clone())) else {
            continue;
        };
        let dir = dir_of(&entry.relpath);
        let text = marker_text(&entry.parsed);
        for (target, forward) in extract_adr_refs(&text) {
            let Ok(Some(target_id)) = lookup_adr_number(&numbers, &entry.repo, &dir, &target)
            else {
                continue;
            };
            if target_id == *doc_id {
                continue;
            }
            edges.insert(if forward {
                (doc_id.clone(), target_id)
            } else {
                (target_id, doc_id.clone())
            });
        }
    }
    let mut sorted_edges: Vec<(String, String)> = edges.into_iter().collect();
    sorted_edges.sort();
    let mut detected: HashMap<(String, String), Vec<Yaml>> = HashMap::new();
    for (new_id, old_id) in sorted_edges {
        if let Some(key) = keys_by_id.get(&new_id) {
            detected
                .entry(key.clone())
                .or_default()
                .push(rel_entry(&old_id, "supersedes"));
        }
        if let Some(key) = keys_by_id.get(&old_id) {
            detected
                .entry(key.clone())
                .or_default()
                .push(rel_entry(&new_id, "superseded-by"));
        }
    }
    detected
}
