//! Census rules: generated and fixture files, suggested excludes and the `cairn.json` merge.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::BufRead as _;
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::config::load_config;
use crate::gitignore::GitIgnoreSpec;
use crate::scanner::{FileInfo, scan_workspace};

const FIXTURE_DIRS: &[&str] = &["fixtures", "__fixtures__", "testdata"];
const GENERATED_DIRS: &[&str] = &["generated", "__generated__"];
const GENERATED_NAME_PARTS: &[&str] = &[".generated.", ".gen."];
const GENERATED_MARKERS: &[&str] = &["@generated", "DO NOT EDIT"];
const MARKER_LINES: usize = 5;

/// What an index run would cover, and the excludes worth adding first.
#[derive(Debug, Default)]
pub struct Census {
    pub files: usize,
    /// Files per language, largest first.
    pub by_language: Vec<(String, usize)>,
    /// Skipped files per reason, largest first.
    pub skipped: Vec<(String, usize)>,
    pub tests: usize,
    pub fixtures: usize,
    pub generated: usize,
    /// One entry per repository that has suggestions.
    pub suggestions: Vec<RepoExcludes>,
}

/// Suggested excludes for one repository's `cairn.json`.
#[derive(Debug, PartialEq, Eq)]
pub struct RepoExcludes {
    pub config: PathBuf,
    pub excludes: Vec<Exclude>,
}

/// One suggested `exclude` entry and the indexed files it drops.
#[derive(Debug, PartialEq, Eq)]
pub struct Exclude {
    pub pattern: String,
    pub files: usize,
    pub kind: &'static str,
}

/// Preview an index run over `workspace`; `is_test` decides on repository-relative paths.
pub fn take_census(workspace: &str, is_test: &dyn Fn(&str) -> bool) -> Result<Census, String> {
    let (files, skips) = scan_workspace(workspace, None)?;
    let mut census = Census {
        files: files.len(),
        by_language: largest_first(files.iter().map(|file| file.language.as_str())),
        skipped: largest_first(skips.iter().map(|skip| skip.reason.as_str())),
        ..Census::default()
    };
    let mut repos: BTreeMap<&str, Vec<&FileInfo>> = BTreeMap::new();
    for file in &files {
        repos.entry(&file.repo_path).or_default().push(file);
    }
    for (repo_root, files) in repos {
        let repo_root = Path::new(repo_root);
        let config = load_config(repo_root)?;
        let include = spec_of(&config.include);
        let exclude = spec_of(&config.exclude);
        let candidates: Vec<Candidate> = files
            .iter()
            .map(|file| {
                let path = file.rel_path.as_str();
                let fixture = has_parent_named(path, FIXTURE_DIRS);
                Candidate {
                    path,
                    test: is_test(path),
                    fixture,
                    in_special_directory: fixture || has_parent_named(path, GENERATED_DIRS),
                    generated: is_generated(file),
                    included: include.is_ignored(path),
                    reincluded: exclude.decision(path) == Some(false),
                }
            })
            .collect();
        census.tests += candidates.iter().filter(|file| file.test).count();
        census.fixtures += candidates.iter().filter(|file| file.fixture).count();
        census.generated += candidates.iter().filter(|file| file.generated).count();
        let excludes = suggest_excludes(&candidates);
        if !excludes.is_empty() {
            census.suggestions.push(RepoExcludes {
                config: repo_root.join("cairn.json"),
                excludes,
            });
        }
    }
    Ok(census)
}

fn spec_of(patterns: &[String]) -> GitIgnoreSpec {
    let lines: Vec<&str> = patterns.iter().map(String::as_str).collect();
    GitIgnoreSpec::from_lines(&lines)
}

fn largest_first<'a>(names: impl Iterator<Item = &'a str>) -> Vec<(String, usize)> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for name in names {
        *counts.entry(name).or_default() += 1;
    }
    let mut counts: Vec<(String, usize)> = counts
        .into_iter()
        .map(|(name, count)| (name.to_string(), count))
        .collect();
    counts.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    counts
}

/// One indexed file as the suggestion rules see it.
struct Candidate<'a> {
    path: &'a str,
    test: bool,
    fixture: bool,
    generated: bool,
    /// Under a directory named for fixtures or generated code.
    in_special_directory: bool,
    /// Matched by `include`, which wins over every exclude.
    included: bool,
    /// Kept by a `!pattern` in `exclude`, which a later entry would override.
    reincluded: bool,
}

impl Candidate<'_> {
    fn may_be_excluded(&self) -> bool {
        !self.test && !self.reincluded && (self.in_special_directory || self.generated)
    }

    fn is_droppable(&self) -> bool {
        self.may_be_excluded() && !self.included
    }
}

fn suggest_excludes(files: &[Candidate]) -> Vec<Exclude> {
    let kept = directories_to_keep(files);
    let droppable = || files.iter().filter(|file| file.is_droppable());
    let targets: BTreeSet<&str> = droppable()
        .map(|file| {
            let mut directories = candidate_directories(file.path).into_iter();
            directories
                .find(|dir| !kept.contains(dir))
                .unwrap_or(file.path)
        })
        .collect();
    let mut dropped: BTreeMap<&str, Vec<&Candidate>> = BTreeMap::new();
    for file in droppable() {
        let outermost = parents(file.path).find(|parent| targets.contains(parent));
        dropped
            .entry(outermost.unwrap_or(file.path))
            .or_default()
            .push(file);
    }
    dropped
        .into_iter()
        .filter_map(|(target, dropped)| {
            let pattern = exclude_pattern(target);
            let spec = GitIgnoreSpec::from_lines(&[&pattern]);
            // A pattern the scanner would not honour is never offered.
            dropped
                .iter()
                .all(|file| spec.is_ignored(file.path))
                .then(|| Exclude {
                    pattern,
                    files: dropped.len(),
                    kind: kind_of(&dropped),
                })
        })
        .collect()
}

/// Every directory with a file below it that no suggestion may drop.
fn directories_to_keep<'a>(files: &[Candidate<'a>]) -> HashSet<&'a str> {
    let mut kept = HashSet::new();
    for file in files.iter().filter(|file| !file.may_be_excluded()) {
        // All directories above a known one are known.
        for parent in parents(file.path).rev() {
            if !kept.insert(parent) {
                break;
            }
        }
    }
    kept
}

/// The directories above a path, outermost first and with a trailing slash.
fn parents(path: &str) -> impl DoubleEndedIterator<Item = &str> {
    path.match_indices('/').map(|(slash, _)| &path[..=slash])
}

fn kind_of(files: &[&Candidate]) -> &'static str {
    if files.iter().all(|file| file.fixture) {
        "fixtures"
    } else if files.iter().all(|file| file.generated) {
        "generated"
    } else {
        "generated, fixtures"
    }
}

/// Directories to try for one file, outermost first and with a trailing slash:
/// from its first fixture or generated directory, else only its parent.
fn candidate_directories(path: &str) -> Vec<&str> {
    let parents: Vec<&str> = parents(path).collect();
    let first_special = parents.iter().position(|parent| {
        let name = parent.trim_end_matches('/').rsplit('/').next();
        name.is_some_and(|name| FIXTURE_DIRS.contains(&name) || GENERATED_DIRS.contains(&name))
    });
    let start = first_special.unwrap_or(parents.len().saturating_sub(1));
    parents[start..].to_vec()
}

/// The `exclude` entry that names exactly `path`, glob characters taken literally.
fn exclude_pattern(path: &str) -> String {
    let mut pattern = String::with_capacity(path.len() + 1);
    // Without an inner slash the pattern would match at any depth.
    if !path.trim_end_matches('/').contains('/') {
        pattern.push('/');
    }
    for (index, ch) in path.char_indices() {
        let leading_marker = index == 0 && matches!(ch, '!' | '#');
        if leading_marker || matches!(ch, '\\' | '*' | '?' | '[') {
            pattern.push('\\');
        }
        pattern.push(ch);
    }
    pattern
}

fn has_parent_named(path: &str, names: &[&str]) -> bool {
    path.rsplit('/').skip(1).any(|dir| names.contains(&dir))
}

fn is_generated(file: &FileInfo) -> bool {
    let name = file.rel_path.rsplit('/').next().unwrap_or_default();
    has_parent_named(&file.rel_path, GENERATED_DIRS)
        || GENERATED_NAME_PARTS.iter().any(|part| name.contains(part))
        || has_generated_marker(&first_lines(Path::new(&file.path)), &file.language)
}

/// The first lines of a file; empty when it cannot be read.
fn first_lines(path: &Path) -> String {
    let mut head = Vec::new();
    if let Ok(file) = std::fs::File::open(path) {
        let mut reader = std::io::BufReader::new(file);
        for _ in 0..MARKER_LINES {
            if !matches!(reader.read_until(b'\n', &mut head), Ok(read) if read > 0) {
                break;
            }
        }
    }
    String::from_utf8_lossy(&head).into_owned()
}

fn has_generated_marker(head: &str, language: &str) -> bool {
    let hash_comments = matches!(language, "python" | "ruby" | "php");
    let slash_comments = !matches!(language, "python" | "ruby");
    let mut rest = head;
    while let Some(ch) = rest.chars().next() {
        let comment = if slash_comments && rest.starts_with("/*") {
            Some(rest[2..].find("*/").map_or(rest.len(), |end| end + 4))
        } else if (slash_comments && rest.starts_with("//")) || (hash_comments && ch == '#') {
            Some(rest.find('\n').unwrap_or(rest.len()))
        } else {
            None
        };
        if let Some(len) = comment
            && GENERATED_MARKERS
                .iter()
                .any(|marker| rest[..len].contains(marker))
        {
            return true;
        }
        let len = comment.unwrap_or_else(|| match ch {
            '"' | '\'' | '`' => quoted_len(rest, ch),
            _ => ch.len_utf8(),
        });
        rest = &rest[len..];
    }
    false
}

/// Length of the string literal that opens `text`; only a backtick string spans lines.
fn quoted_len(text: &str, quote: char) -> usize {
    let mut escaped = false;
    for (index, ch) in text.char_indices().skip(1) {
        if ch == '\n' && quote != '`' {
            return index;
        }
        if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == quote {
            return index + 1;
        }
    }
    text.len()
}

/// `text` (a `cairn.json`) with the missing `patterns` appended to `exclude`.
/// The text is spliced, not printed again, so number spellings and layout survive.
pub fn merge_excludes(text: &str, patterns: &[&str]) -> Result<String, String> {
    let root: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let object = root.as_object().ok_or("expected a JSON object")?;
    let present = match object.get("exclude") {
        None => &[][..],
        Some(value) => value
            .as_array()
            .ok_or("exclude must be a list of strings")?
            .as_slice(),
    };
    let known: HashSet<&str> = present.iter().filter_map(|entry| entry.as_str()).collect();
    let added: Vec<String> = patterns
        .iter()
        .filter(|pattern| !known.contains(**pattern))
        .map(|pattern| serde_json::Value::from(*pattern).to_string())
        .collect();
    if added.is_empty() {
        return Ok(text.to_string());
    }

    let new_list = format!("[\n    {}\n  ]", added.join(",\n    "));
    let Some(list) = exclude_span(text) else {
        let end = text.rfind('}').ok_or("expected a JSON object")?;
        let members = text[..end].trim_end();
        let comma = if object.is_empty() { "" } else { "," };
        return Ok(format!(
            "{members}{comma}\n  \"exclude\": {new_list}\n{}",
            &text[end..]
        ));
    };
    if present.is_empty() {
        return Ok(format!(
            "{}{new_list}{}",
            &text[..list.start],
            &text[list.end..]
        ));
    }
    let entries = &text[list.start + 1..list.end - 1];
    let gap = &entries[..entries.len() - entries.trim_start().len()];
    let gap = if gap.is_empty() { " " } else { gap };
    let last_entry_end = list.start + 1 + entries.trim_end().len();
    let appended: String = added.iter().map(|entry| format!(",{gap}{entry}")).collect();
    Ok(format!(
        "{}{appended}{}",
        &text[..last_entry_end],
        &text[last_entry_end..]
    ))
}

/// Byte range of the top-level `exclude` value in valid JSON; of repeated keys the last one counts.
fn exclude_span(text: &str) -> Option<Range<usize>> {
    let skip_space = |at: usize| text.len() - text[at..].trim_start().len();
    let mut span = None;
    let mut at = skip_space(text.find('{')? + 1);
    while !text[at..].starts_with('}') {
        let key_end = value_end(text, at)?;
        let key: String = serde_json::from_str(&text[at..key_end]).ok()?;
        let value_start = skip_space(skip_space(key_end) + 1);
        let value_end = value_end(text, value_start)?;
        if key == "exclude" {
            span = Some(value_start..value_end);
        }
        at = skip_space(value_end);
        if text[at..].starts_with(',') {
            at = skip_space(at + 1);
        }
    }
    span
}

fn value_end(text: &str, start: usize) -> Option<usize> {
    let mut values =
        serde_json::Deserializer::from_str(&text[start..]).into_iter::<serde::de::IgnoredAny>();
    values.next()?.ok()?;
    Some(start + values.byte_offset())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(config: Option<&str>, files: &[(&str, &str)]) -> tempfile::TempDir {
        let root = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir(root.path().join(".git")).expect("repo marker");
        if let Some(config) = config {
            std::fs::write(root.path().join("cairn.json"), config).expect("config");
        }
        for (path, text) in files {
            let path = root.path().join(path);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
            std::fs::write(path, text).expect("source");
        }
        root
    }

    fn census_of(root: &tempfile::TempDir) -> Census {
        take_census(&root.path().to_string_lossy(), &|path| {
            path.contains(".spec.ts")
        })
        .expect("census")
    }

    fn suggested(census: &Census) -> Vec<(&str, usize, &str)> {
        census
            .suggestions
            .iter()
            .flat_map(|repo| &repo.excludes)
            .map(|exclude| (exclude.pattern.as_str(), exclude.files, exclude.kind))
            .collect()
    }

    const CODE: &str = "export const a = 1;\n";

    #[test]
    fn census_suggests_whole_directories_only_when_nothing_else_is_in_them() {
        let root = repo(
            None,
            &[
                ("src/app.ts", CODE),
                ("src/app.spec.ts", CODE),
                ("src/generated/client.ts", CODE),
                ("src/generated/models/user.ts", CODE),
                ("src/mixed/api.gen.ts", CODE),
                ("src/mixed/hand.ts", CODE),
                ("src/tested/api.gen.ts", CODE),
                ("src/tested/api.gen.spec.ts", CODE),
                ("src/proto/a.generated.ts", CODE),
                ("src/proto/v1/b.ts", "// Code generated. DO NOT EDIT.\n"),
                ("test/fixtures/order.js", CODE),
                ("lib/__fixtures__/data.ts", CODE),
                ("lib/__fixtures__/data.spec.ts", CODE),
                ("lib/__fixtures__/orders/first.ts", CODE),
                ("src/generated/spec/client.spec.ts", CODE),
                ("fixtures/seed.ts", CODE),
                ("src/fixtures.ts", CODE),
            ],
        );
        let census = census_of(&root);

        assert_eq!(census.files, 17);
        assert_eq!(
            census.by_language,
            [
                ("typescript".to_string(), 16),
                ("javascript".to_string(), 1)
            ]
        );
        assert_eq!((census.tests, census.fixtures, census.generated), (4, 5, 8));
        assert_eq!(
            suggested(&census),
            [
                ("/fixtures/", 1, "fixtures"),
                ("lib/__fixtures__/data.ts", 1, "fixtures"),
                ("lib/__fixtures__/orders/", 1, "fixtures"),
                ("src/generated/client.ts", 1, "generated"),
                ("src/generated/models/", 1, "generated"),
                ("src/mixed/api.gen.ts", 1, "generated"),
                ("src/proto/", 2, "generated"),
                ("src/tested/api.gen.ts", 1, "generated"),
                ("test/fixtures/", 1, "fixtures"),
            ]
        );
    }

    #[test]
    fn census_leaves_out_what_the_configuration_already_excludes_or_keeps() {
        let root = repo(
            Some(
                r#"{"exclude": ["old/generated/", "part/generated/*", "!part/generated/keep.ts"],
                    "include": ["kept/generated/", "half/generated/a.ts"]}"#,
            ),
            &[
                ("app.ts", CODE),
                ("old/generated/a.ts", CODE),
                ("kept/generated/a.ts", CODE),
                ("part/generated/a.ts", CODE),
                ("part/generated/keep.ts", CODE),
                ("half/generated/a.ts", CODE),
                ("half/generated/b.ts", CODE),
            ],
        );
        let census = census_of(&root);

        assert_eq!(census.skipped, [("config_exclude".to_string(), 2)]);
        assert_eq!(suggested(&census), [("half/generated/", 1, "generated")]);
    }

    #[test]
    fn census_patterns_take_glob_characters_literally_and_silence_the_next_run() {
        let root = repo(
            None,
            &[
                ("app/[id]/generated/page.ts", CODE),
                ("app/i/generated/page.ts", CODE),
                ("#tmp/fixtures/a.ts", CODE),
                ("!odd/fixtures/a.ts", CODE),
                ("#root.gen.ts", CODE),
                ("deep/#root.gen.ts/hand.ts", CODE),
            ],
        );
        let census = census_of(&root);
        let patterns: Vec<&str> = suggested(&census).iter().map(|entry| entry.0).collect();
        assert_eq!(
            patterns,
            [
                r"\!odd/fixtures/",
                r"/\#root.gen.ts",
                r"\#tmp/fixtures/",
                r"app/\[id]/generated/",
                "app/i/generated/",
            ]
        );

        let config = merge_excludes("{}", &patterns).expect("merge");
        std::fs::write(root.path().join("cairn.json"), config).expect("config");
        let second = census_of(&root);
        assert_eq!(suggested(&second), []);
        assert_eq!(second.files, 1, "only the hand-written file stays");
    }

    #[test]
    fn census_counts_a_generated_marker_only_in_a_comment_near_the_top() {
        let cases = [
            ("// Code generated by x. DO NOT EDIT.\n", "go", true),
            ("/**\n * tool\n * @generated\n */\n", "typescript", true),
            ("#!/usr/bin/env python\n# @generated\n", "python", true),
            ("<?php\n# DO NOT EDIT\n", "php", true),
            ("const a = 1; // @generated\n", "javascript", true),
            ("const a = '// @generated';\n", "typescript", false),
            ("const a = `\n// DO NOT EDIT\n`;\n", "typescript", false),
            ("const a = 'it\\'s // DO NOT EDIT';\n", "typescript", false),
            ("print('DO NOT EDIT')\n", "python", false),
            ("#define X \"DO NOT EDIT\"\n", "c", false),
            ("/* a */ call('@generated');\n", "typescript", false),
        ];
        for (head, language, expected) in cases {
            assert_eq!(has_generated_marker(head, language), expected, "{head:?}");
        }

        let root = repo(
            None,
            &[
                ("fifth.ts", "\n\n\n\n// @generated\n"),
                ("sixth.ts", "\n\n\n\n\n// @generated\n"),
            ],
        );
        assert_eq!(
            suggested(&census_of(&root)),
            [("/fifth.ts", 1, "generated")]
        );
    }

    fn candidate(path: &str, kind: usize) -> Candidate<'_> {
        Candidate {
            path,
            test: kind == 1,
            fixture: has_parent_named(path, FIXTURE_DIRS),
            generated: kind == 2 || has_parent_named(path, GENERATED_DIRS),
            in_special_directory: has_parent_named(path, FIXTURE_DIRS)
                || has_parent_named(path, GENERATED_DIRS),
            included: kind == 3,
            reincluded: kind == 4,
        }
    }

    #[test]
    fn suggested_folders_do_not_each_go_through_every_file() {
        const FOLDERS: usize = 300;
        let time_with = |ordinary: usize| {
            let paths: Vec<String> = (0..FOLDERS)
                .map(|n| format!("src/part{n}/generated/a.ts"))
                .chain((0..ordinary).map(|n| format!("src/part{}/file{n}.ts", n % FOLDERS)))
                .collect();
            let files: Vec<Candidate> = paths.iter().map(|path| candidate(path, 0)).collect();
            (0..2)
                .map(|_| {
                    let started = std::time::Instant::now();
                    assert_eq!(suggest_excludes(&files).len(), FOLDERS);
                    started.elapsed()
                })
                .min()
                .expect("a time")
        };
        let (many, none) = (time_with(FOLDERS * 40), time_with(0));
        assert!(
            many < none * 5,
            "{many:?} with ordinary files, {none:?} without"
        );
    }

    #[test]
    fn suggestions_equal_those_of_a_check_of_every_file_for_every_folder() {
        const NAMES: [&str; 9] = [
            "a",
            "b",
            "generated",
            "fixtures",
            "[id]",
            "#x",
            "!y",
            "a b ",
            "a\\*",
        ];
        let drops_only_candidates = |dir: &str, files: &[Candidate]| {
            let pattern = exclude_pattern(dir);
            let spec = GitIgnoreSpec::from_lines(&[&pattern]);
            files.iter().all(|file| {
                let inside = file.path.starts_with(dir);
                spec.is_ignored(file.path) == inside && (!inside || file.may_be_excluded())
            })
        };
        let mut state = 0x2545_F491_4F6C_DD1D_u64;
        let mut random = |below: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 33) as usize % below
        };
        for round in 0..300 {
            let paths: BTreeSet<String> = (0..1 + random(25))
                .map(|n| {
                    let folders: String = (0..random(5))
                        .map(|_| NAMES[random(9)].to_string() + "/")
                        .collect();
                    format!("{folders}f{}.ts", n % 3)
                })
                .collect();
            let files: Vec<Candidate> = paths
                .iter()
                .map(|path| candidate(path, [0, 0, 0, 1, 2, 2, 3, 4][random(8)]))
                .collect();

            let mut targets: BTreeSet<&str> = BTreeSet::new();
            for file in files.iter().filter(|file| file.is_droppable()) {
                let directory = candidate_directories(file.path)
                    .into_iter()
                    .find(|dir| drops_only_candidates(dir, &files));
                targets.insert(directory.unwrap_or(file.path));
            }
            let outermost = targets.iter().filter(|target| {
                !targets.iter().any(|other| {
                    other != *target && other.ends_with('/') && target.starts_with(other)
                })
            });
            let expected: Vec<Exclude> = outermost
                .map(|target| {
                    let dropped: Vec<&Candidate> = files
                        .iter()
                        .filter(|file| file.is_droppable())
                        .filter(|file| {
                            file.path == *target
                                || (target.ends_with('/') && file.path.starts_with(target))
                        })
                        .collect();
                    Exclude {
                        pattern: exclude_pattern(target),
                        files: dropped.len(),
                        kind: kind_of(&dropped),
                    }
                })
                .collect();

            assert_eq!(
                suggest_excludes(&files),
                expected,
                "round {round}: {paths:?}"
            );
        }
    }

    #[test]
    fn census_merge_changes_nothing_but_the_exclude_list() {
        let cases = [
            ("{}\n", "{\n  \"exclude\": [\n    \"b/\"\n  ]\n}\n"),
            (
                "{\"z\": 1e5, \"a\": {\"exclude\": []}}",
                "{\"z\": 1e5, \"a\": {\"exclude\": []},\n  \"exclude\": [\n    \"b/\"\n  ]\n}",
            ),
            (
                "{\"exclude\": [], \"n\": 123456789012345678901234567890}",
                "{\"exclude\": [\n    \"b/\"\n  ], \"n\": 123456789012345678901234567890}",
            ),
            (
                "{\"exclude\":[\"a]}\\\"\"],\"x\":\"a\\/b\"}",
                "{\"exclude\":[\"a]}\\\"\", \"b/\"],\"x\":\"a\\/b\"}",
            ),
            (
                "{\n\t\"exclude\": [\n\t\t\"a\"\n\t],\n\t\"include\": []\n}\n",
                "{\n\t\"exclude\": [\n\t\t\"a\",\n\t\t\"b/\"\n\t],\n\t\"include\": []\n}\n",
            ),
            ("{\"exclude\": [\"b/\"]}", "{\"exclude\": [\"b/\"]}"),
            (
                "{\"exclude\": [\"x\"], \"exclude\": [\"y\"]}",
                "{\"exclude\": [\"x\"], \"exclude\": [\"y\", \"b/\"]}",
            ),
        ];
        for (before, after) in cases {
            assert_eq!(merge_excludes(before, &["b/"]).as_deref(), Ok(after));
        }
        for invalid in ["", "{", "[]", "{\"exclude\": \"a\"}"] {
            assert!(merge_excludes(invalid, &["b/"]).is_err(), "{invalid:?}");
        }
    }
}
