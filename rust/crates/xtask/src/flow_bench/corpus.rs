//! Bench corpus: the fixture app, its stories with expected answers, the planted gaps and the grep baseline.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use regex::Regex;
use serde::Deserialize;
use walkdir::WalkDir;

use super::score::tokens;
use crate::check_doc_links::repo_root;

pub(crate) const FIXTURE: &str = "conduit-mini";

const STOPWORDS: &[&str] = &[
    "able",
    "about",
    "acceptance",
    "after",
    "again",
    "also",
    "already",
    "anyone",
    "been",
    "before",
    "belongs",
    "being",
    "both",
    "cannot",
    "criteria",
    "does",
    "each",
    "else",
    "every",
    "from",
    "gets",
    "have",
    "into",
    "later",
    "longer",
    "more",
    "only",
    "other",
    "same",
    "should",
    "show",
    "shows",
    "some",
    "start",
    "than",
    "that",
    "their",
    "them",
    "themselves",
    "then",
    "there",
    "these",
    "they",
    "this",
    "those",
    "together",
    "twice",
    "under",
    "want",
    "when",
    "where",
    "which",
    "while",
    "will",
    "with",
    "without",
    "your",
];

#[derive(Deserialize, Clone)]
pub(crate) struct Step {
    pub(crate) file: String,
    pub(crate) symbol: String,
}

#[derive(Deserialize, Clone)]
pub(crate) struct Criterion {
    pub(crate) id: String,
    pub(crate) file: String,
    pub(crate) symbol: String,
    pub(crate) evidence: String,
}

#[derive(Deserialize, Clone)]
pub(crate) struct Expected {
    pub(crate) steps: Vec<Step>,
    pub(crate) criteria: Vec<Criterion>,
}

#[derive(Clone)]
pub(crate) struct Story {
    pub(crate) name: String,
    pub(crate) text: String,
    pub(crate) expected: Expected,
}

#[derive(Deserialize, Clone)]
pub(crate) struct Gap {
    pub(crate) id: String,
    pub(crate) story: String,
    pub(crate) criterion: String,
    pub(crate) file: String,
    pub(crate) find: String,
    pub(crate) replace: String,
}

#[derive(Deserialize)]
struct GapFile {
    gaps: Vec<Gap>,
}

#[derive(Deserialize, Clone)]
pub(crate) struct BenchTerm {
    pub(crate) term: String,
    pub(crate) code: String,
    #[serde(default)]
    pub(crate) aliases: Vec<String>,
}

impl BenchTerm {
    /// The `cairn term add` arguments that store it.
    pub(crate) fn add_args(&self) -> Vec<&str> {
        let mut args = vec!["term", "add", &self.term, "--code", &self.code];
        for alias in &self.aliases {
            args.extend(["--alias", alias]);
        }
        args
    }
}

#[derive(Deserialize)]
struct TermFile {
    terms: Vec<BenchTerm>,
}

pub(crate) struct GrepBaseline {
    pub(crate) tokens: usize,
    pub(crate) files_read: usize,
    pub(crate) file_recall: f64,
}

pub(crate) fn bench_root() -> PathBuf {
    repo_root().join("rust").join("golden").join("bench")
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|err| format!("read {}: {err}", path.display()))
}

pub(crate) fn load_stories(root: &Path) -> Result<Vec<Story>, String> {
    let dir = root.join("stories");
    let entries = fs::read_dir(&dir).map_err(|err| format!("read {}: {err}", dir.display()))?;
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            name.strip_suffix(".md").map(str::to_owned)
        })
        .collect();
    names.sort();
    names
        .into_iter()
        .map(|name| {
            let text = read(&dir.join(format!("{name}.md")))?;
            let answer = dir.join(format!("{name}.expected.json"));
            let expected = serde_json::from_str(&read(&answer)?)
                .map_err(|err| format!("parse {}: {err}", answer.display()))?;
            Ok(Story {
                name,
                text,
                expected,
            })
        })
        .collect()
}

/// A story told in business words, with the title of the original it rewords.
pub(crate) struct Retold {
    pub(crate) original_title: String,
    pub(crate) story: Story,
}

pub(crate) struct Reworded {
    pub(crate) terms: Vec<BenchTerm>,
    pub(crate) stories: Vec<Retold>,
}

/// The business terms every bench that uses business words shares.
pub(crate) fn load_terms(root: &Path) -> Result<Vec<BenchTerm>, String> {
    let path = root.join("reworded").join("terms.json");
    let file: TermFile = serde_json::from_str(&read(&path)?)
        .map_err(|err| format!("parse {}: {err}", path.display()))?;
    Ok(file.terms)
}

pub(crate) fn load_reworded(root: &Path, stories: &[Story]) -> Result<Reworded, String> {
    let dir = root.join("reworded");
    let mut retold = Vec::new();
    for original in stories {
        let path = dir.join(format!("{}.md", original.name));
        if path.exists() {
            let title = original.text.lines().next().unwrap_or_default();
            let mut story = original.clone();
            story.text = read(&path)?;
            retold.push(Retold {
                original_title: title.trim_start_matches("# ").to_string(),
                story,
            });
        }
    }
    Ok(Reworded {
        terms: load_terms(root)?,
        stories: retold,
    })
}

pub(crate) fn load_gaps(root: &Path) -> Result<Vec<Gap>, String> {
    let path = root.join("gaps.json");
    let parsed: GapFile = serde_json::from_str(&read(&path)?)
        .map_err(|err| format!("parse {}: {err}", path.display()))?;
    Ok(parsed.gaps)
}

/// Every file under `dir` as (slash-separated relative path, contents), sorted by path.
pub(crate) fn fixture_files(dir: &Path) -> Result<Vec<(String, String)>, String> {
    let mut files = Vec::new();
    for entry in WalkDir::new(dir).sort_by_file_name() {
        let entry = entry.map_err(|err| format!("walk {}: {err}", dir.display()))?;
        if !entry.file_type().is_file() {
            continue;
        }
        let rel = entry
            .path()
            .strip_prefix(dir)
            .map_err(|err| err.to_string())?
            .components()
            .map(|part| part.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        files.push((rel, read(entry.path())?));
    }
    Ok(files)
}

pub(crate) fn copy_tree(src: &Path, dst: &Path) -> Result<(), String> {
    for (rel, body) in fixture_files(src)? {
        let target = dst.join(&rel);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("mkdir {}: {err}", parent.display()))?;
        }
        fs::write(&target, body).map_err(|err| format!("write {}: {err}", target.display()))?;
    }
    Ok(())
}

fn single_match<'a>(body: &'a str, needle: &str, label: &str) -> Result<&'a str, String> {
    match body.matches(needle).count() {
        1 => Ok(body),
        count => Err(format!(
            "{label}: expected exactly one match, found {count}"
        )),
    }
}

/// Apply one planted gap to a fixture copy rooted at `repo`.
pub(crate) fn plant(repo: &Path, gap: &Gap) -> Result<(), String> {
    let path = repo.join(&gap.file);
    let body = read(&path)?;
    single_match(&body, &gap.find, &format!("gap {}", gap.id))?;
    fs::write(&path, body.replacen(&gap.find, &gap.replace, 1))
        .map_err(|err| format!("write {}: {err}", path.display()))
}

fn is_criterion_line(line: &str) -> bool {
    line.split_once(". ")
        .is_some_and(|(head, _)| !head.is_empty() && head.chars().all(|c| c.is_ascii_digit()))
}

pub(crate) fn check_symbol(
    files: &[(String, String)],
    file: &str,
    symbol: &str,
) -> Result<String, String> {
    let body = files
        .iter()
        .find(|(rel, _)| rel == file)
        .map(|(_, body)| body.clone())
        .ok_or_else(|| format!("{file}: not in the fixture"))?;
    let definition = Regex::new(&format!(
        r"\b(?:function|class|interface)\s+{}\b",
        regex::escape(symbol)
    ))
    .map_err(|err| err.to_string())?;
    if !definition.is_match(&body) {
        return Err(format!("{file}: does not define {symbol}"));
    }
    Ok(body)
}

/// The corpus contract: answers name real definitions, criteria match the story text, gaps apply once.
pub(crate) fn validate(root: &Path) -> Result<(), String> {
    let files = fixture_files(&root.join(FIXTURE))?;
    let stories = load_stories(root)?;
    let mut problems = Vec::new();
    for story in &stories {
        let listed = story.text.lines().filter(|l| is_criterion_line(l)).count();
        if listed != story.expected.criteria.len() {
            problems.push(format!(
                "{}: {listed} criteria in the story, {} in the answer",
                story.name,
                story.expected.criteria.len()
            ));
        }
        for step in &story.expected.steps {
            if let Err(err) = check_symbol(&files, &step.file, &step.symbol) {
                problems.push(format!("{}: {err}", story.name));
            }
        }
        for (idx, criterion) in story.expected.criteria.iter().enumerate() {
            if criterion.id != format!("AC{}", idx + 1) {
                problems.push(format!(
                    "{}: criterion {idx} is {}",
                    story.name, criterion.id
                ));
            }
            match check_symbol(&files, &criterion.file, &criterion.symbol) {
                Ok(body) if !body.contains(&criterion.evidence) => problems.push(format!(
                    "{}: {} evidence not in {}",
                    story.name, criterion.id, criterion.file
                )),
                Ok(_) => {}
                Err(err) => problems.push(format!("{}: {err}", story.name)),
            }
        }
    }
    for gap in load_gaps(root)? {
        let story = stories.iter().find(|s| s.name == gap.story);
        if !story.is_some_and(|s| s.expected.criteria.iter().any(|c| c.id == gap.criterion)) {
            problems.push(format!(
                "gap {}: no {} in story {}",
                gap.id, gap.criterion, gap.story
            ));
        }
        let body = files
            .iter()
            .find(|(rel, _)| *rel == gap.file)
            .map(|(_, b)| b);
        match body {
            Some(body) => {
                if let Err(err) = single_match(body, &gap.find, &format!("gap {}", gap.id)) {
                    problems.push(err);
                }
            }
            None => problems.push(format!("gap {}: {} not in the fixture", gap.id, gap.file)),
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

pub(crate) fn keywords(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .map(str::to_ascii_lowercase)
        .filter(|word| word.len() >= 4 && !word.chars().all(|c| c.is_ascii_digit()))
        .filter(|word| !STOPWORDS.contains(&word.as_str()))
        .collect()
}

/// Grep the story keywords case-insensitively and read every matching file whole.
pub(crate) fn grep_baseline(files: &[(String, String)], story: &Story) -> GrepBaseline {
    let words = keywords(&story.text);
    let read: Vec<&(String, String)> = files
        .iter()
        .filter(|(_, body)| {
            let lower = body.to_ascii_lowercase();
            words.iter().any(|word| lower.contains(word.as_str()))
        })
        .collect();
    let wanted: BTreeSet<&str> = story
        .expected
        .steps
        .iter()
        .map(|step| step.file.as_str())
        .collect();
    let hits = wanted
        .iter()
        .filter(|file| read.iter().any(|(rel, _)| rel == *file))
        .count();
    GrepBaseline {
        tokens: read.iter().map(|(_, body)| tokens(body)).sum(),
        files_read: read.len(),
        file_recall: super::score::ratio(hits, wanted.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_in_corpus_is_consistent() {
        validate(&bench_root()).unwrap();
    }
}
