//! Rust-source extraction for the module-map gate: imports, production size, write SQL.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use regex::Regex;
use tree_sitter::{Node, Tree};

use crate::comment_style::{decode_source, is_generated, parse_rust, preorder};

/// Per-file facts the module-map gate needs, production code only.
#[derive(Debug, Default, PartialEq)]
pub struct FileFacts {
    /// Non-blank lines outside `#[cfg(test)]` items (0 for test-only and generated files).
    pub prod_lines: usize,
    /// Path roots from `use` trees and inline scoped paths (`crate::a`, `cairn_query::b`).
    pub imports: BTreeSet<String>,
    /// Bare table names written by prod string literals (`INSERT`/`REPLACE`/`UPDATE`/`DELETE`).
    pub writes: BTreeSet<String>,
}

/// Read, decode, and extract facts for one source file.
pub fn extract(rel: &str, bytes: &[u8]) -> Result<FileFacts, String> {
    let source = decode_source(bytes).map_err(|err| format!("{rel}: {err}"))?;
    if stem(rel) == "tests" || is_generated(&source) {
        return Ok(FileFacts::default());
    }
    let tree = parse_rust(&source).map_err(|err| format!("{rel}: {err}"))?;
    let test_rows = test_rows(&tree, source.as_bytes());
    Ok(FileFacts {
        prod_lines: prod_lines(&source, &test_rows),
        imports: imports(&tree, source.as_bytes(), &test_rows),
        writes: writes(&tree, source.as_bytes(), &test_rows),
    })
}

fn stem(rel: &str) -> &str {
    rel.rsplit('/')
        .next()
        .unwrap_or(rel)
        .trim_end_matches(".rs")
}

/// Rows inside `#[cfg(test)]`-gated items, as inclusive (start, end) pairs.
fn test_rows(tree: &Tree, source: &[u8]) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    for node in preorder(tree.root_node()) {
        if node.kind() != "attribute_item" || !is_test_attr(text(&node, source)) {
            continue;
        }
        let Some(item) = next_sibling(&node) else {
            continue;
        };
        // The attribute line itself belongs to the gated item.
        spans.push((node.start_position().row, item.end_position().row));
    }
    spans
}

fn next_sibling<'a>(node: &Node<'a>) -> Option<Node<'a>> {
    let parent = node.parent()?;
    let mut cursor = parent.walk();
    let siblings: Vec<Node> = parent.children(&mut cursor).collect();
    let pos = siblings.iter().position(|c| c.id() == node.id())?;
    siblings.get(pos + 1).copied()
}

/// `#[cfg(test)]`, including `all`/`any` groups; whole-word `test` inside `cfg(...)`.
fn is_test_attr(text: &str) -> bool {
    let Some(start) = text.find("cfg(") else {
        return false;
    };
    let inner = &text[start + 4..];
    let mut depth = 1usize;
    let mut end = inner.len();
    for (offset, ch) in inner.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    end = offset;
                    break;
                }
            }
            _ => {}
        }
    }
    inner[..end]
        .split(|ch: char| !ch.is_alphanumeric() && ch != '_')
        .any(|token| token == "test")
}

fn prod_lines(source: &str, test_rows: &[(usize, usize)]) -> usize {
    source
        .split('\n')
        .enumerate()
        .filter(|(row, line)| !line.trim().is_empty() && !in_rows(*row, test_rows))
        .count()
}

fn in_rows(row: usize, rows: &[(usize, usize)]) -> bool {
    rows.iter().any(|(start, end)| row >= *start && row <= *end)
}

fn imports(tree: &Tree, source: &[u8], test_rows: &[(usize, usize)]) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for node in preorder(tree.root_node()) {
        if in_rows(node.start_position().row, test_rows) {
            continue;
        }
        match node.kind() {
            "use_declaration" => {
                let Some(argument) = node.child_by_field_name("argument") else {
                    continue;
                };
                found.extend(expand_use_spec(text(&argument, source)));
            }
            "scoped_identifier" | "scoped_type_identifier" => {
                // Only the longest scoped chain is collected; nested prefixes add nothing.
                if node.parent().is_some_and(|parent| {
                    matches!(
                        parent.kind(),
                        "scoped_identifier" | "scoped_type_identifier"
                    )
                }) {
                    continue;
                }
                if let Some(path) = scoped_path(&node, source)
                    && is_tracked_root(&path)
                {
                    found.insert(path);
                }
            }
            _ => {}
        }
    }
    found
}

/// Reconstruct `a::b::c` from nested scoped identifier nodes; None for other shapes.
fn scoped_path(node: &Node, source: &[u8]) -> Option<String> {
    match node.kind() {
        "identifier" | "crate" | "super" | "self" => Some(text(node, source).to_string()),
        "scoped_identifier" | "scoped_type_identifier" => {
            let path = scoped_path(&node.child_by_field_name("path")?, source)?;
            let name = text(&node.child_by_field_name("name")?, source).to_string();
            Some(format!("{path}::{name}"))
        }
        _ => None,
    }
}

fn is_tracked_root(path: &str) -> bool {
    let root = path.split("::").next().unwrap_or(path);
    root == "crate" || root == "super" || root == "self" || root.starts_with("cairn_")
}

/// Expand a `use` argument (`a::{b::{c, d}, e as f, *}`) into full path strings.
pub fn expand_use_spec(spec: &str) -> Vec<String> {
    let mut out = Vec::new();
    expand_into("", spec.trim(), &mut out);
    out.sort();
    out.dedup();
    out
}

fn expand_into(prefix: &str, rest: &str, out: &mut Vec<String>) {
    let rest = rest.trim();
    let Some(brace) = rest.find('{') else {
        if let Some(path) = join_path(prefix, &strip_alias(rest)) {
            out.push(path);
        }
        return;
    };
    let head = rest[..brace].trim().trim_end_matches("::").trim();
    let base = join_path(prefix, head).unwrap_or_default();
    let Some(close) = matching_brace(rest, brace) else {
        return;
    };
    for item in split_group(&rest[brace + 1..close]) {
        expand_into(&base, &item, out);
    }
    let tail = rest[close + 1..].trim_start_matches(',').trim();
    if !tail.is_empty() {
        expand_into(&base, tail, out);
    }
}

fn matching_brace(rest: &str, open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (offset, byte) in rest.as_bytes()[open..].iter().enumerate() {
        match byte {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(open + offset);
                }
            }
            _ => {}
        }
    }
    None
}

fn split_group(group: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut depth = 0usize;
    let mut current = String::new();
    for ch in group.chars() {
        match ch {
            '{' => {
                depth += 1;
                current.push(ch);
            }
            '}' => {
                depth -= 1;
                current.push(ch);
            }
            ',' if depth == 0 => items.push(std::mem::take(&mut current)),
            _ => current.push(ch),
        }
    }
    items.push(current);
    items
        .into_iter()
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
        .collect()
}

fn strip_alias(item: &str) -> String {
    let item = item.trim();
    item.split_once(" as ")
        .map(|(path, _)| path.trim().to_string())
        .unwrap_or_else(|| item.to_string())
}

/// `*`, `self`, empty items and `x::*` collapse to the prefix; None when nothing is named.
fn join_path(prefix: &str, item: &str) -> Option<String> {
    let item = item.trim();
    if item.is_empty() || item == "*" || item == "self" {
        return (!prefix.is_empty()).then(|| prefix.to_string());
    }
    if let Some(head) = item.strip_suffix("::*") {
        return Some(if prefix.is_empty() {
            head.to_string()
        } else {
            format!("{prefix}::{head}")
        });
    }
    Some(if prefix.is_empty() {
        item.to_string()
    } else {
        format!("{prefix}::{item}")
    })
}

fn writes(tree: &Tree, source: &[u8], test_rows: &[(usize, usize)]) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for node in preorder(tree.root_node()) {
        if node.kind() != "string_literal" || in_rows(node.start_position().row, test_rows) {
            continue;
        }
        found.extend(write_tables(text(&node, source)));
    }
    found
}

/// Bare table names written by INSERT/REPLACE/UPDATE/DELETE in a SQL literal.
/// Schema-qualified targets (`main.t`, even interpolated `main.{t}`) and
/// interpolated SQL (`{t}`) stay invisible.
fn write_tables(sql: &str) -> Vec<String> {
    static INTO: OnceLock<Regex> = OnceLock::new();
    static UPDATE: OnceLock<Regex> = OnceLock::new();
    let into = INTO.get_or_init(|| {
        Regex::new(
            r"(INSERT\s+(?:OR\s+(?:REPLACE|IGNORE|ABORT|FAIL|ROLLBACK)\s+)?INTO|REPLACE\s+INTO|DELETE\s+FROM)\s+([A-Za-z_][A-Za-z0-9_]*)",
        )
        .expect("valid into regex")
    });
    let update = UPDATE.get_or_init(|| {
        Regex::new(r"\bUPDATE\s+([A-Za-z_][A-Za-z0-9_]*)\s+SET\b").expect("valid update regex")
    });
    let mut tables: Vec<String> = into
        .captures_iter(sql)
        .filter(|caps| {
            let whole = caps.get(0).expect("regex capture 0");
            !sql[whole.end()..].trim_start().starts_with('.')
        })
        .map(|caps| caps[2].to_string())
        .collect();
    tables.extend(update.captures_iter(sql).map(|caps| caps[1].to_string()));
    tables.sort();
    tables.dedup();
    tables
}

fn text<'a>(node: &Node, source: &'a [u8]) -> &'a str {
    node.utf8_text(source).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(source: &str) -> FileFacts {
        extract("src/lib.rs", source.as_bytes()).expect("extracts")
    }

    #[test]
    fn use_trees_expand_nested_braces_self_aliases_and_globs() {
        let spec = "crate::a::{b::{c, d as e}, f, *}";
        assert_eq!(
            expand_use_spec(spec),
            vec![
                "crate::a",
                "crate::a::b::c",
                "crate::a::b::d",
                "crate::a::f"
            ]
        );
        assert_eq!(
            expand_use_spec("super::x::{self, y::*}"),
            vec!["super::x", "super::x::y"]
        );
        assert_eq!(
            expand_use_spec("cairn_query::graph"),
            vec!["cairn_query::graph"]
        );
        assert_eq!(
            expand_use_spec("crate::{auth, healthz}"),
            vec!["crate::auth", "crate::healthz"]
        );
        assert_eq!(expand_use_spec("crate::*"), vec!["crate"]);
    }

    #[test]
    fn facts_collect_imports_and_skip_test_ranges() {
        let source = "\
use crate::graph::SymbolSet;
use cairn_store::schema::open_store;
pub fn f() -> usize { crate::nav::SEED_CAP }

#[cfg(test)]
mod tests {
    use crate::blast::BlastResult;
    use cairn_query::tools_km::Bundle;
    fn g() -> usize { crate::tasks::Task::default() }
}
";
        let found = facts(source);
        assert_eq!(found.prod_lines, 3);
        assert_eq!(
            found.imports.into_iter().collect::<Vec<_>>(),
            vec![
                "cairn_store::schema::open_store",
                "crate::graph::SymbolSet",
                "crate::nav::SEED_CAP"
            ]
        );
    }

    #[test]
    fn write_statements_attribute_bare_tables_only() {
        let source = "\
const A: &str = \"INSERT INTO repos (id) VALUES (?1)\";
const B: &str = \"INSERT OR IGNORE INTO transitive_edges SELECT 1\";
const C: &str = \"DELETE FROM edges WHERE id = 1\";
const D: &str = \"UPDATE edges SET target_id = ?1\";
const E: &str = \"INSERT INTO main.files SELECT 1\";
const F: &str = \"INSERT INTO main.{table} ({columns}) SELECT {columns} FROM srcdb.{table}\";
const H: &str = \"INSERT INTO {table} VALUES (1)\";
const I: &str = \"INSERT INTO files(rowid) VALUES (1)\";
#[cfg(test)]
mod tests {
    const H: &str = \"INSERT INTO marker VALUES (1)\";
}
";
        let found = facts(source);
        assert_eq!(
            found.writes.into_iter().collect::<Vec<_>>(),
            vec!["edges", "files", "repos", "transitive_edges"]
        );
    }

    #[test]
    fn test_only_files_and_generated_files_report_nothing() {
        assert_eq!(
            extract("src/tests.rs", b"use crate::x;").expect("ok"),
            FileFacts::default()
        );
        let generated = b"// Generated by prost-build. DO NOT EDIT.\nuse crate::x;\n";
        assert_eq!(
            extract("src/proto.rs", generated).expect("ok"),
            FileFacts::default()
        );
    }

    #[test]
    fn test_attr_matches_only_whole_word_test_inside_cfg() {
        assert!(is_test_attr("#[cfg(test)]"));
        assert!(is_test_attr("#[cfg(all(test, feature = \"local-embed\"))]"));
        assert!(!is_test_attr("#[cfg(feature = \"contest\")]"));
        assert!(!is_test_attr("#[cfg(feature = \"local-embed\")]"));
    }
}
