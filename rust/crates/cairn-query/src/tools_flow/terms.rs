//! Business terms: words people say, read as the words the code uses. They apply to story
//! and query text only, never to code, so an alias cannot change what the code means.

use std::collections::HashSet;

use rusqlite::Connection;
use serde_json::{Value, json};
use yaml_rust2::Yaml;

use super::story_text::{TermUse, Vocabulary, concepts, phrase_stems, query_words};
use crate::graph::find_definition;
use crate::tools_km::{Bundle, Concept, ToolError, slugify, ys};
use crate::tools_search::SymbolRow;
use crate::word_search::word_symbols_of_each;

const TERM_TYPE: &str = "Business Term";
const TERMS_PREFIX: &str = "terms/";

/// One confirmed business term, stored as `terms/<slug>.md` in the knowledge bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Term {
    pub title: String,
    pub meaning: Option<String>,
    pub aliases: Vec<String>,
    /// The word or identifier the code uses for it.
    pub code: String,
}

impl Term {
    fn from_concept(concept: &Concept) -> Option<Self> {
        if concept.type_ != TERM_TYPE {
            return None;
        }
        let aliases = match concept.ext("term_aliases") {
            Some(Yaml::Array(items)) => items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect(),
            _ => Vec::new(),
        };
        Some(Self {
            title: concept.title.clone()?,
            meaning: concept.description.clone(),
            aliases,
            code: concept.ext_str("term_code")?.to_string(),
        })
    }

    fn id(&self) -> String {
        format!("{TERMS_PREFIX}{}", slugify(&self.title))
    }

    fn spoken(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.title).chain(&self.aliases)
    }

    pub fn to_json(&self) -> Value {
        json!({
            "term": self.title,
            "code": self.code,
            "aliases": self.aliases,
            "meaning": self.meaning,
        })
    }
}

/// One spoken phrase and the code concepts it stands for.
#[derive(Debug, Clone)]
pub(crate) struct Rule {
    stems: Vec<String>,
    pub concepts: Vec<String>,
    pub term: String,
    pub code: String,
}

impl Rule {
    pub fn used_as(&self, phrase: String) -> TermUse {
        TermUse {
            phrase,
            term: self.term.clone(),
            code: self.code.clone(),
        }
    }
}

/// The workspace's terms ready to match, longest phrase first.
#[derive(Debug, Clone, Default)]
pub(crate) struct Lexicon {
    rules: Vec<Rule>,
}

impl Lexicon {
    pub fn load(bundle: &Bundle) -> Self {
        Self::new(&terms(bundle))
    }

    /// A phrase two terms claim is left out: guessing its meaning would be worse than none.
    pub fn new(terms: &[Term]) -> Self {
        let all: Vec<Rule> = terms
            .iter()
            .flat_map(|term| {
                term.spoken().map(|phrase| Rule {
                    stems: phrase_stems(phrase),
                    concepts: concepts(&term.code),
                    term: term.title.clone(),
                    code: term.code.clone(),
                })
            })
            .filter(|rule| !rule.stems.is_empty())
            .collect();
        let contested = |rule: &Rule| {
            all.iter()
                .any(|other| other.stems == rule.stems && other.concepts != rule.concepts)
        };
        let mut rules: Vec<Rule> = all.iter().filter(|r| !contested(r)).cloned().collect();
        rules.sort_by_key(|rule| std::cmp::Reverse(rule.stems.len()));
        Self { rules }
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// Plain words only: an identifier in the query is already the code's own word.
    fn reword(&self, query: &str) -> Option<Translation> {
        let tokens: Vec<&str> = query.split_whitespace().collect();
        let stems: Vec<String> = tokens
            .iter()
            .map(|token| match phrase_stems(token).as_slice() {
                [stem] => stem.clone(),
                _ => String::new(),
            })
            .collect();
        let (mut out, mut used) = (Vec::new(), Vec::<TermUse>::new());
        let mut i = 0;
        while i < tokens.len() {
            let Some((rule, len)) = self.match_at(&stems[i..]) else {
                out.push(tokens[i]);
                i += 1;
                continue;
            };
            out.push(rule.code.as_str());
            if !used.iter().any(|u| u.term == rule.term) {
                used.push(rule.used_as(tokens[i..i + len].join(" ").to_lowercase()));
            }
            i += len;
        }
        let query = out.join(" ");
        (!used.is_empty() && !query.eq_ignore_ascii_case(&tokens.join(" ")))
            .then_some(Translation { query, used })
    }

    /// The longest rule matching the start of `stems`, and how many words it covers.
    pub fn match_at(&self, stems: &[String]) -> Option<(&Rule, usize)> {
        self.rules
            .iter()
            .find(|rule| stems.starts_with(&rule.stems))
            .map(|rule| (rule, rule.stems.len()))
    }
}

/// A search query with its business terms read as code words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Translation {
    query: String,
    used: Vec<TermUse>,
}

impl Translation {
    /// Symbol searches to try, best first: the whole reworded query, the same words run
    /// together as in `deleteArticle`, then each code word.
    pub fn patterns(&self) -> Vec<String> {
        let mut out = vec![self.query.clone(), self.query.replace(' ', "")];
        out.extend(self.used.iter().map(|term| term.code.clone()));
        let mut seen = HashSet::new();
        out.retain(|pattern| seen.insert(pattern.clone()));
        out
    }

    /// How many of the reworded query's words a symbol name carries.
    pub fn coverage(&self, name: &str) -> usize {
        let carried = phrase_stems(name);
        let asked: HashSet<String> = phrase_stems(&self.query).into_iter().collect();
        asked.iter().filter(|stem| carried.contains(stem)).count()
    }

    /// `Terms used: bulletin = article`.
    pub fn line(&self) -> String {
        terms_line(&self.used)
    }
}

/// Fewer rows per pattern would leave the coverage sort too little to choose from.
const PATTERN_POOL: usize = 50;

/// Word search for the query and for what its business terms make of it.
pub fn code_symbols(
    conn: &Connection,
    query: &str,
    translation: Option<&Translation>,
    kind: Option<&str>,
    limit: usize,
) -> rusqlite::Result<Vec<SymbolRow>> {
    let mut patterns = translation.map(Translation::patterns).unwrap_or_default();
    patterns.push(query.to_string());
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    for matched in word_symbols_of_each(conn, &patterns, kind, limit.max(PATTERN_POOL))? {
        rows.extend(matched.into_iter().filter(|r| seen.insert(r.id.clone())));
    }
    if let Some(translation) = translation {
        rows.sort_by_key(|row| std::cmp::Reverse(translation.coverage(&row.name)));
    }
    rows.truncate(limit);
    Ok(rows)
}

pub(crate) fn terms_line(used: &[TermUse]) -> String {
    let pairs: Vec<String> = used
        .iter()
        .map(|u| format!("{} = {}", u.phrase, u.code))
        .collect();
    format!("Terms used: {}", pairs.join(", "))
}

/// The query reworded by the workspace's terms; None when no term applies, when it is a
/// wildcard pattern, or when it already names a symbol.
pub fn translate(conn: &Connection, bundle: &Bundle, query: &str) -> Option<Translation> {
    if query.contains(['*', '%']) {
        return None;
    }
    let lexicon = Lexicon::load(bundle);
    if lexicon.is_empty() {
        return None;
    }
    let translation = lexicon.reword(query)?;
    let names_a_symbol = find_definition(conn, query.trim(), 1).is_ok_and(|rows| {
        rows.first()
            .is_some_and(|row| row.name.eq_ignore_ascii_case(query.trim()))
    });
    (!names_a_symbol).then_some(translation)
}

const HINT_WORDS: usize = 3;

/// What to do when a short query names nothing the code does: it may be a business word.
pub(crate) fn unknown_word_hint(conn: &Connection, query: &str) -> Option<String> {
    let words = query_words(query)?;
    let asked = concepts(query);
    if words > HINT_WORDS || asked.is_empty() {
        return None;
    }
    let vocab = Vocabulary::load(conn).ok()?;
    let known = asked.iter().any(|c| vocab.names(c));
    (!known).then(|| {
        let query = query.trim();
        format!(
            "No symbol name contains '{query}'. If the code calls it something else, ask the \
             user to confirm, then run `cairn term add \"{query}\" --code <code word>`."
        )
    })
}

/// Every readable term, ordered by file name.
pub fn terms(bundle: &Bundle) -> Vec<Term> {
    bundle
        .list_concepts(Some(TERMS_PREFIX))
        .into_iter()
        .filter_map(|id| Term::from_concept(&bundle.read_concept(&id).ok()?))
        .collect()
}

/// Store a term; returns warnings about words that will not help matching. A term or phrase
/// that is already taken is refused.
pub fn add_term(conn: &Connection, bundle: &Bundle, term: &Term) -> Result<Vec<String>, ToolError> {
    if phrase_stems(&term.code).is_empty() {
        return Err(ToolError("the code word needs a letter or digit".into()));
    }
    if let Some(blank) = term.spoken().find(|p| phrase_stems(p).is_empty()) {
        return Err(ToolError(format!("{blank:?} has no letter or digit")));
    }
    let _lock = bundle.lock()?;
    for known in terms(bundle) {
        if known.id() == term.id() {
            return Err(ToolError(format!(
                "term '{}' already exists; remove it first to change it",
                known.title
            )));
        }
        let taken = term.spoken().find(|phrase| {
            known
                .spoken()
                .any(|other| phrase_stems(other) == phrase_stems(phrase))
        });
        if let Some(phrase) = taken {
            return Err(ToolError(format!(
                "'{phrase}' already belongs to the term '{}'",
                known.title
            )));
        }
    }
    let mut concept = Concept {
        type_: TERM_TYPE.to_string(),
        title: Some(term.title.clone()),
        description: term.meaning.clone(),
        concept_id: term.id(),
        body: format!("In the code: {}\n", term.code),
        extensions: vec![
            ("term_code".to_string(), ys(&term.code)),
            (
                "term_aliases".to_string(),
                Yaml::Array(term.aliases.iter().map(ys).collect()),
            ),
        ],
        ..Concept::default()
    };
    bundle.write_concept(&mut concept)?;
    let vocab = Vocabulary::load(conn).map_err(|e| ToolError(e.to_string()))?;
    let code = concepts(&term.code);
    let unknown = !code.iter().any(|c| vocab.names(c));
    Ok(unknown
        .then(|| {
            format!(
                "no symbol name contains '{}'; the term helps only where code lines mention it",
                term.code
            )
        })
        .into_iter()
        .collect())
}

/// Delete the term with this title or slug; false when there is none.
pub fn remove_term(bundle: &Bundle, name: &str) -> Result<bool, ToolError> {
    let _lock = bundle.lock()?;
    let wanted = slugify(name);
    let Some(term) = terms(bundle)
        .into_iter()
        .find(|t| slugify(&t.title) == wanted)
    else {
        return Ok(false);
    };
    let path = bundle.concept_file(&term.id())?;
    std::fs::remove_file(&path)
        .map_err(|e| ToolError(format!("cannot remove {}: {e}", path.display())))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::super::story_text::parse_story;
    use super::*;

    fn term(title: &str, code: &str, aliases: &[&str]) -> Term {
        Term {
            title: title.to_string(),
            meaning: None,
            aliases: aliases.iter().map(|a| (*a).to_string()).collect(),
            code: code.to_string(),
        }
    }

    #[test]
    fn story_text_reads_terms_as_code_words() {
        let lexicon = Lexicon::new(&[
            term("Bulletin", "article", &["news flash"]),
            term("Flash", "banner", &[]),
            term("Login account", "credential", &["account"]),
            term("Billing account", "ledger", &["account"]),
        ]);
        for (text, expected) in [
            ("Bulletins", vec!["articl"]),
            ("a news flash and a flash", vec!["articl", "banner"]),
            ("the account", vec!["account"]),
            ("billing accounts", vec!["ledger"]),
        ] {
            let story = parse_story(text, &lexicon);
            let mut found: Vec<&String> = story.weights.keys().collect();
            found.sort();
            assert_eq!(found, expected, "{text}");
        }
        let story = parse_story("Delete a bulletin", &lexicon);
        assert_eq!(story.word("articl"), "bulletin");
        assert_eq!(story.terms_used().len(), 1);
    }

    #[test]
    fn code_symbols_rank_the_reworded_query_first() {
        let dir = tempfile::tempdir().expect("dir");
        let conn = cairn_store::schema::open_initialized(&dir.path().join("store.kg")).expect("db");
        conn.execute_batch(
            "INSERT INTO repos (id, name, path) VALUES ('r', 'r', '.');
             INSERT INTO files (id, repo_id, path, language) VALUES
               ('f', 'r', 'a.py', 'python'),
               ('g', 'r', 'delete/article.py', 'python');
             INSERT INTO symbols (id, file_id, name, kind, line_start) VALUES
               ('s1', 'f', 'delete_user', 'function', 1),
               ('s2', 'f', 'deleteArticle', 'function', 2),
               ('s3', 'f', 'show_article', 'function', 3),
               ('s4', 'g', 'run', 'function', 1);",
        )
        .expect("symbols");
        let lexicon = Lexicon::new(&[term("Bulletin", "article", &[])]);
        let translation = lexicon.reword("delete bulletin");
        let found = |translation: Option<&Translation>, limit| {
            let rows = code_symbols(&conn, "delete bulletin", translation, None, limit);
            let names: Vec<String> = rows.expect("search").into_iter().map(|r| r.name).collect();
            names
        };
        assert_eq!(found(None, 5), ["delete_user", "deleteArticle", "run"]);
        assert_eq!(
            found(translation.as_ref(), 5),
            ["deleteArticle", "delete_user", "show_article", "run"]
        );
        assert_eq!(found(translation.as_ref(), 1), ["deleteArticle"]);
    }

    #[test]
    fn queries_are_reworded_but_identifiers_are_not() {
        let lexicon = Lexicon::new(&[term("Handle", "username", &["screen name"])]);
        for (query, expected) in [
            ("handle", Some("username")),
            (
                "find screen names",
                Some("find username, findusername, username"),
            ),
            ("handleErrors", None),
            ("handle_errors", None),
            ("username", None),
        ] {
            let translation = lexicon.reword(query);
            let patterns = translation.map(|t| t.patterns().join(", "));
            assert_eq!(patterns.as_deref(), expected, "{query}");
        }
    }
}
