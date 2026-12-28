//! Code ranking by the words of a query.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use rusqlite::Connection;

use crate::tools_search::{SymbolRow, keyword_symbols};

const NAME_WEIGHT: f64 = 5.0;
const QUALIFIED_NAME_WEIGHT: f64 = 2.0;
const PATH_WEIGHT: f64 = 3.0;
const DOC_WEIGHT: f64 = 1.0;
const FIELD_WEIGHTS: [f64; 4] = [NAME_WEIGHT, QUALIFIED_NAME_WEIGHT, PATH_WEIGHT, DOC_WEIGHT];
const NAME_WORD_DAMPING: f64 = 0.1;
const MODULE_FACTOR: f64 = 0.5;
/// One bit each in a word mask.
const MAX_QUERY_WORDS: usize = u64::BITS as usize;
const STOP_WORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "by", "can", "do", "does", "for", "from", "how",
    "i", "if", "in", "into", "is", "it", "its", "my", "of", "on", "or", "should", "so", "that",
    "the", "their", "then", "there", "they", "this", "to", "want", "was", "we", "were", "what",
    "when", "where", "which", "who", "why", "will", "with", "you", "your",
];

/// Symbols matching any word of `query` in their name, qualified name, path or doc comment,
/// best first; exact names lead.
pub fn word_symbols(
    conn: &Connection,
    query: &str,
    kind: Option<&str>,
    limit: usize,
) -> rusqlite::Result<Vec<SymbolRow>> {
    let found = word_symbols_of_each(conn, &[query], kind, limit)?;
    Ok(found.into_iter().next().unwrap_or_default())
}

/// `word_symbols` for several queries, with one pass over the symbols for all of them.
pub(crate) fn word_symbols_of_each<Q: AsRef<str>>(
    conn: &Connection,
    queries: &[Q],
    kind: Option<&str>,
    limit: usize,
) -> rusqlite::Result<Vec<Vec<SymbolRow>>> {
    let mut asked: Vec<Asked> = queries.iter().map(|q| Asked::new(q.as_ref())).collect();
    if asked.iter().any(Asked::has_words) {
        scan(conn, &mut asked, kind)?;
    }
    asked
        .into_iter()
        .map(|asked| asked.into_rows(conn, kind, limit))
        .collect()
}

/// One query and what a pass over the symbols found for it.
struct Asked<'q> {
    query: &'q str,
    lower: String,
    single: bool,
    words: QueryWords,
    /// Symbols holding each word.
    holding: Vec<usize>,
    candidates: Vec<Candidate>,
}

impl<'q> Asked<'q> {
    fn new(query: &'q str) -> Self {
        let query = query.trim();
        let single = !query.contains(char::is_whitespace);
        let words = if single && query.contains('*') {
            QueryWords(Vec::new())
        } else {
            QueryWords::new(query)
        };
        Self {
            query,
            lower: query.to_lowercase(),
            single,
            holding: vec![0; words.0.len()],
            words,
            candidates: Vec::new(),
        }
    }

    fn has_words(&self) -> bool {
        !self.words.0.is_empty()
    }

    fn exact_group(&self, name: &str, qualified_name: Option<&str>) -> u8 {
        let names = [Some(name), qualified_name];
        if names.contains(&Some(self.query)) {
            return 0;
        }
        let in_any_case = names
            .iter()
            .flatten()
            .any(|n| n.to_lowercase() == self.lower);
        if in_any_case { 1 } else { 2 }
    }

    fn into_rows(
        mut self,
        conn: &Connection,
        kind: Option<&str>,
        limit: usize,
    ) -> rusqlite::Result<Vec<SymbolRow>> {
        self.candidates.sort_by(Candidate::order);
        self.candidates.truncate(limit);
        let mut rows: Vec<SymbolRow> = self.candidates.into_iter().map(|c| c.row).collect();
        // A single name also finds what only its spelling matches, such as a part of a word.
        if self.single && rows.len() < limit {
            let most = i64::try_from(limit).unwrap_or(i64::MAX);
            let by_name = keyword_symbols(conn, self.query, kind, most)?;
            let seen: HashSet<String> = rows.iter().map(|row| row.id.clone()).collect();
            let extra = by_name.into_iter().filter(|row| !seen.contains(&row.id));
            rows.extend(extra.take(limit - rows.len()));
        }
        Ok(rows)
    }
}

/// The distinct stems a query asks for.
struct QueryWords(Vec<String>);

impl QueryWords {
    fn new(query: &str) -> Self {
        let mut words = split_words(query);
        if words.iter().any(|w| !STOP_WORDS.contains(&w.as_str())) {
            words.retain(|w| !STOP_WORDS.contains(&w.as_str()));
        }
        let mut seen = HashSet::new();
        let stems = words.iter().map(|w| stem(w));
        Self(
            stems
                .filter(|s| seen.insert(s.clone()))
                .take(MAX_QUERY_WORDS)
                .collect(),
        )
    }

    /// Bit `i` is set when `field` holds the query word `i`.
    fn held_by(&self, field: &str) -> u64 {
        // A stem is a prefix of its word, so most fields need no splitting.
        let lower = field.to_lowercase();
        if !self.0.iter().any(|word| lower.contains(word.as_str())) {
            return 0;
        }
        split_words(field)
            .iter()
            .map(|w| stem(w))
            .filter_map(|s| self.0.iter().position(|word| *word == s))
            .fold(0, |mask, i| mask | 1 << i)
    }
}

struct Candidate {
    row: SymbolRow,
    /// 0 for the query as spelled, 1 for it in another case, 2 for the rest.
    group: u8,
    /// Word mask per field, in `FIELD_WEIGHTS` order.
    fields: [u64; 4],
    score: f64,
}

impl Candidate {
    fn held(&self) -> u64 {
        self.fields.iter().fold(0, |all, mask| all | mask)
    }

    fn score(&self, idf: &[f64]) -> f64 {
        let held = self.held();
        let weighted: f64 = idf
            .iter()
            .enumerate()
            .map(|(i, idf)| {
                let weights = self.fields.iter().zip(FIELD_WEIGHTS);
                let holding = weights.filter(|(mask, _)| *mask & (1 << i) != 0);
                idf * holding.map(|(_, weight)| weight).sum::<f64>()
            })
            .sum();
        let coverage = f64::from(held.count_ones()) / idf.len() as f64;
        let damping = 1.0 + NAME_WORD_DAMPING * split_words(&self.row.name).len() as f64;
        let factor = if self.row.kind == "module" {
            MODULE_FACTOR
        } else {
            1.0
        };
        weighted * coverage / damping * factor
    }

    fn order(&self, other: &Self) -> Ordering {
        self.group
            .cmp(&other.group)
            .then_with(|| other.score.total_cmp(&self.score))
            .then_with(|| location(&self.row).cmp(&location(&other.row)))
    }
}

/// What orders hits of one score.
fn location(row: &SymbolRow) -> (&str, &str, Option<i64>, Option<&str>, &str, &str) {
    let qualified_name = row.qualified_name.as_deref();
    (
        &row.repo,
        &row.file_path,
        row.line_start,
        qualified_name,
        &row.name,
        &row.kind,
    )
}

/// One pass over all symbols: no table of words, so an index of any age answers alike.
fn scan(conn: &Connection, asked: &mut [Asked], kind: Option<&str>) -> rusqlite::Result<()> {
    let mut stmt = conn.prepare("SELECT id, path, repo_id FROM files")?;
    let files: HashMap<String, (String, String, Vec<u64>)> = stmt
        .query_map([], |row| {
            let path: String = row.get(1)?;
            let masks = asked.iter().map(|a| a.words.held_by(&path)).collect();
            Ok((row.get(0)?, (path, row.get(2)?, masks)))
        })?
        .collect::<rusqlite::Result<_>>()?;

    let mut stmt = conn.prepare(
        "SELECT id, kind, name, qualified_name, line_start, docstring, file_id FROM symbols",
    )?;
    let mut rows = stmt.query([])?;
    let mut symbols = 0usize;
    while let Some(row) = rows.next()? {
        let file_id: String = row.get(6)?;
        let Some((path, repo, path_masks)) = files.get(&file_id) else {
            continue;
        };
        symbols += 1;
        let name: String = row.get(2)?;
        let qualified_name: Option<String> = row.get(3)?;
        let docstring: Option<String> = row.get(5)?;
        for (asked, path_mask) in asked.iter_mut().zip(path_masks) {
            if !asked.has_words() {
                continue;
            }
            let held_by = |field: Option<&str>| field.map_or(0, |f| asked.words.held_by(f));
            let fields = [
                asked.words.held_by(&name),
                held_by(qualified_name.as_deref()),
                *path_mask,
                held_by(docstring.as_deref()),
            ];
            let held = fields.iter().fold(0, |all, mask| all | mask);
            for (i, count) in asked.holding.iter_mut().enumerate() {
                *count += usize::from(held & (1 << i) != 0);
            }
            let group = asked.exact_group(&name, qualified_name.as_deref());
            if held == 0 && group == 2 {
                continue;
            }
            let symbol_kind: String = row.get(1)?;
            if kind.is_some_and(|k| k != symbol_kind) {
                continue;
            }
            asked.candidates.push(Candidate {
                row: SymbolRow {
                    id: row.get(0)?,
                    kind: symbol_kind,
                    name: name.clone(),
                    qualified_name: qualified_name.clone(),
                    file_path: path.clone(),
                    line_start: row.get(4)?,
                    repo: repo.clone(),
                },
                group,
                fields,
                score: 0.0,
            });
        }
    }

    for asked in asked {
        let idf: Vec<f64> = asked
            .holding
            .iter()
            .map(|&count| (symbols as f64 / count.max(1) as f64).ln_1p())
            .collect();
        for candidate in &mut asked.candidates {
            candidate.score = candidate.score(&idf);
        }
    }
    Ok(())
}

pub(crate) fn split_words(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut words = Vec::new();
    let mut current = String::new();
    for (i, &ch) in chars.iter().enumerate() {
        if !ch.is_alphanumeric() {
            if !current.is_empty() {
                words.push(std::mem::take(&mut current).to_lowercase());
            }
            continue;
        }
        let prev = if i > 0 { chars[i - 1] } else { ' ' };
        let next_lower = chars.get(i + 1).is_some_and(|c| c.is_lowercase());
        let camel = ch.is_uppercase()
            && (prev.is_lowercase()
                || prev.is_ascii_digit()
                || (prev.is_uppercase() && next_lower));
        if camel && !current.is_empty() {
            words.push(std::mem::take(&mut current).to_lowercase());
        }
        current.push(ch);
    }
    if !current.is_empty() {
        words.push(current.to_lowercase());
    }
    words
}

pub(crate) fn stem(word: &str) -> String {
    let mut stemmed = word.to_string();
    for suffix in ["ing", "ed", "es", "s"] {
        if stemmed.len() > suffix.len() + 2 && stemmed.ends_with(suffix) && !stemmed.ends_with("ss")
        {
            stemmed.truncate(stemmed.len() - suffix.len());
            break;
        }
    }
    if stemmed.len() > 3 && stemmed.ends_with('e') {
        stemmed.pop();
    }
    stemmed
}

#[cfg(test)]
mod tests {
    use super::*;

    type Sym<'a> = (&'a str, &'a str, &'a str, &'a str);

    /// A store of `(path, kind, name, doc comment)` symbols, one per line in that order.
    fn store(symbols: &[Sym<'_>]) -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().expect("dir");
        let conn = cairn_store::schema::open_initialized(&dir.path().join("store.kg")).expect("db");
        conn.execute(
            "INSERT INTO repos (id, name, path) VALUES ('r', 'r', '.')",
            [],
        )
        .expect("repo");
        for (line, (path, kind, name, doc)) in symbols.iter().enumerate() {
            conn.execute(
                "INSERT OR IGNORE INTO files (id, repo_id, path, language) \
                 VALUES (?1, 'r', ?1, 'python')",
                [path],
            )
            .expect("file");
            conn.execute(
                "INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, docstring) \
                 VALUES (?1, ?2, ?3, ?3, ?4, ?5, ?6)",
                rusqlite::params![format!("s{line}"), path, name, kind, line as i64, doc],
            )
            .expect("symbol");
        }
        (dir, conn)
    }

    fn names(conn: &Connection, query: &str) -> Vec<String> {
        let rows = word_symbols(conn, query, None, 10).expect("search");
        rows.into_iter().map(|row| row.name).collect()
    }

    fn functions<'a>(path: &'a str, names: &[&'a str]) -> Vec<Sym<'a>> {
        names.iter().map(|n| (path, "function", *n, "")).collect()
    }

    #[test]
    fn several_words_match_names_split_at_underscores_and_case() {
        let (_dir, conn) = store(&functions(
            "a.py",
            &[
                "deleteArticle",
                "delete_article",
                "parseHTTPRequest",
                "deletearticle_log",
            ],
        ));
        for query in ["delete article", "Deleted Articles"] {
            assert_eq!(
                names(&conn, query),
                ["deleteArticle", "delete_article"],
                "{query}"
            );
        }
        assert_eq!(names(&conn, "parse http request"), ["parseHTTPRequest"]);
        // No word of this spelling is in `deleteArticle`, yet it is the name asked for.
        let first = word_symbols(&conn, "DELETEARTICLE", None, 1).expect("search");
        assert_eq!(first[0].name, "deleteArticle");
    }

    #[test]
    fn paths_and_doc_comments_are_searched_and_more_words_rank_higher() {
        let (_dir, conn) = store(&[
            ("billing/invoice.py", "function", "run", ""),
            ("z.py", "function", "helper", "Sends the invoice by mail."),
            ("a.py", "function", "other", ""),
        ]);
        assert_eq!(names(&conn, "invoice mail"), ["helper", "run"]);
    }

    #[test]
    fn rare_words_short_names_and_code_over_modules_rank_first() {
        let (_dir, conn) = store(&functions(
            "a.py",
            &["cacheOne", "cacheTwo", "cacheThree", "evictAll"],
        ));
        assert_eq!(names(&conn, "cache evict")[0], "evictAll");

        let (_dir, conn) = store(&[
            ("a.py", "module", "billing", ""),
            ("a.py", "function", "billing_report_row_builder", ""),
            ("a.py", "function", "billing_report", ""),
        ]);
        assert_eq!(
            names(&conn, "the billing totals"),
            ["billing_report", "billing_report_row_builder", "billing"]
        );
    }

    #[test]
    fn equal_scores_are_ordered_by_path_then_line() {
        let (_dir, conn) = store(&[
            ("b.py", "function", "load_user", ""),
            ("a.py", "function", "user_load", ""),
            ("a.py", "function", "load_user", ""),
        ]);
        let rows = word_symbols(&conn, "load user", None, 10).expect("search");
        let places: Vec<(&str, i64)> = rows
            .iter()
            .map(|r| (r.file_path.as_str(), r.line_start.unwrap_or_default()))
            .collect();
        assert_eq!(places, [("a.py", 1), ("a.py", 2), ("b.py", 0)]);
    }

    #[test]
    fn a_single_name_leads_with_itself_and_keeps_part_and_wildcard_hits() {
        let (_dir, conn) = store(&[
            ("a.py", "function", "save_all", ""),
            ("a.py", "module", "Save", ""),
            ("a.py", "module", "save", ""),
            ("a.py", "class", "unsaved", ""),
        ]);
        assert_eq!(
            names(&conn, "save"),
            ["save", "Save", "save_all", "unsaved"]
        );
        assert_eq!(names(&conn, "SAVEALL"), [""; 0]);
        assert_eq!(names(&conn, "UNSAVED"), ["unsaved"]);
        assert_eq!(names(&conn, "nsav"), ["unsaved"]);
        assert_eq!(names(&conn, "uns*"), ["unsaved"]);
        let classes = word_symbols(&conn, "save all", Some("class"), 10).expect("search");
        assert!(classes.is_empty(), "no class holds either word");
        let limited = word_symbols(&conn, "save", None, 2).expect("search");
        assert_eq!(limited.len(), 2);
    }

    #[test]
    fn queries_of_common_words_or_signs_never_fail() {
        let (_dir, conn) = store(&functions("a.py", &["articles", "is_ready", "to_do"]));
        assert_eq!(names(&conn, "where is the article"), ["articles"]);
        assert_eq!(names(&conn, "to do"), ["to_do"]);
        for query in ["the", "???", "? !", ""] {
            word_symbols(&conn, query, None, 10).expect(query);
        }
        assert_eq!(names(&conn, "? !"), [""; 0]);
        let (_dir, empty) = store(&[]);
        for query in ["the", "???", "delete article"] {
            assert_eq!(names(&empty, query), [""; 0], "{query}");
        }
    }
}
