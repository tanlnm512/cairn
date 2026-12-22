//! Story text: title, acceptance criteria, and the concepts prose and code both reduce to.

use std::collections::{BTreeMap, HashMap, HashSet};

use rusqlite::Connection;

use super::terms::Lexicon;

/// Region weights for story concepts: the title names the feature, the "I want" clause its action.
const TITLE_WEIGHT: f64 = 3.0;
const WANT_WEIGHT: f64 = 2.0;
const OTHER_WEIGHT: f64 = 0.5;
/// A concept carried by more than this share of symbol names is too common to be evidence.
const GENERIC_SHARE: f64 = 0.2;

const STOPWORDS: &[&str] = &[
    "a",
    "an",
    "the",
    "and",
    "or",
    "of",
    "to",
    "in",
    "on",
    "for",
    "with",
    "without",
    "as",
    "at",
    "i",
    "me",
    "my",
    "we",
    "our",
    "us",
    "you",
    "your",
    "it",
    "its",
    "is",
    "are",
    "be",
    "been",
    "being",
    "was",
    "were",
    "am",
    "that",
    "this",
    "these",
    "those",
    "so",
    "can",
    "could",
    "should",
    "would",
    "will",
    "must",
    "may",
    "might",
    "want",
    "wants",
    "need",
    "needs",
    "only",
    "also",
    "all",
    "any",
    "anyone",
    "anybody",
    "else",
    "one",
    "some",
    "each",
    "every",
    "no",
    "not",
    "never",
    "cannot",
    "t",
    "don",
    "doesn",
    "isn",
    "aren",
    "than",
    "then",
    "there",
    "their",
    "them",
    "they",
    "which",
    "who",
    "whom",
    "what",
    "when",
    "where",
    "while",
    "how",
    "why",
    "after",
    "before",
    "by",
    "from",
    "into",
    "onto",
    "over",
    "under",
    "up",
    "down",
    "out",
    "about",
    "again",
    "same",
    "just",
    "very",
    "too",
    "more",
    "most",
    "less",
    "other",
    "another",
    "such",
    "own",
    "able",
    "given",
    "via",
    "per",
    "have",
    "having",
    "had",
    "do",
    "does",
    "did",
    "done",
    "let",
    "lets",
    "success",
    "successful",
    "successfully",
    "return",
    "returns",
    "returned",
    "response",
    "responds",
    "request",
    "requests",
    "result",
    "results",
    "site",
    "app",
    "page",
    "if",
    "const",
    "var",
    "function",
    "export",
    "import",
    "void",
    "string",
    "number",
    "boolean",
    "null",
    "undefined",
    "true",
    "false",
    "this",
    "self",
    "req",
    "res",
    "ctx",
    "fn",
    "def",
    "pub",
    "async",
    "await",
    "static",
    "public",
    "private",
    "class",
    "interface",
    "type",
    "struct",
    "impl",
    "mut",
    "val",
    "end",
    "for",
    "id",
    "ids",
    "new",
    "throw",
    "reject",
    "rejected",
    "rejects",
    "error",
    "errors",
    "user",
    "users",
    "visitor",
    "someone",
    "somebody",
    "person",
    "people",
];

/// Token runs that stand for one concept, matched before stemming.
const PHRASES: &[(&[&str], &str)] = &[
    (&["does", "not", "exist"], "notfound"),
    (&["doesn", "t", "exist"], "notfound"),
    (&["do", "not", "exist"], "notfound"),
    (&["not", "found"], "notfound"),
    (&["signed", "in"], "auth"),
    (&["logged", "in"], "auth"),
    (&["log", "in"], "login"),
    (&["sign", "in"], "login"),
    (&["sign", "up"], "register"),
    (&["plain", "text"], "plaintext"),
    (&["alphabetical", "order"], "sort"),
    (&["only", "once"], "once"),
    (&["validation", "error"], "validation"),
    (&["not", "allowed"], "forbidden"),
    (&["auth", "token"], "token"),
    (&["access", "token"], "token"),
    (&["bearer", "token"], "token"),
];

/// Presentation and CRUD verbs: they rank entries but never stand as a criterion's evidence.
pub(crate) const WEAK_CONCEPTS: [&str; 4] = ["read", "create", "save", "update"];

/// Stem families folded into one concept so story prose meets code names.
const SYNONYMS: &[(&str, &[&str])] = &[
    ("delete", &["delet", "remov", "destroy", "eras"]),
    (
        "auth",
        &[
            "auth",
            "authent",
            "authenticat",
            "authentication",
            "authoriz",
            "authorization",
        ],
    ),
    ("login", &["login", "logon", "signin"]),
    (
        "register",
        &[
            "register",
            "registration",
            "registr",
            "signup",
            "enrol",
            "enroll",
        ],
    ),
    (
        "validation",
        &["validat", "validation", "invalid", "unprocessabl"],
    ),
    (
        "unauthorized",
        &["unauthoriz", "unauthorized", "unauthent", "unauthenticat"],
    ),
    ("forbidden", &["forbidden", "forbid", "prohibit"]),
    (
        "self",
        &[
            "yourself", "themselv", "himself", "herself", "myself", "oneself",
        ],
    ),
    (
        "once",
        &[
            "twic", "onc", "duplicat", "dup", "dedup", "uniqu", "distinct", "already", "has",
            "exist", "set",
        ],
    ),
    ("sort", &["sort", "alphabet", "alphabetical", "order"]),
    ("blank", &["blank", "empty", "trim"]),
    ("save", &["sav", "insert", "stor", "persist"]),
    ("create", &["creat", "publish", "add"]),
    ("token", &["token", "jwt"]),
    (
        "hash",
        &["hash", "salt", "bcrypt", "digest", "scrypt", "argon"],
    ),
    (
        "read",
        &["show", "load", "get", "view", "fetch", "read", "display"],
    ),
    ("update", &["updat", "edit", "chang", "modif"]),
];

/// One acceptance criterion in story order.
#[derive(Debug, Clone)]
pub(crate) struct Criterion {
    pub id: String,
    pub text: String,
    pub concepts: Vec<String>,
}

#[derive(Debug, Default)]
pub(crate) struct ParsedStory {
    pub title: String,
    pub criteria: Vec<Criterion>,
    pub weights: BTreeMap<String, f64>,
    words: BTreeMap<String, String>,
    terms_used: Vec<TermUse>,
}

/// A business term the story used: the phrase as written and what it was read as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermUse {
    pub phrase: String,
    pub term: String,
    pub code: String,
}

impl ParsedStory {
    /// Each term once, in story order.
    pub fn terms_used(&self) -> &[TermUse] {
        &self.terms_used
    }

    /// Words of the title, the "I want" clause and the criteria.
    pub fn asked(&self) -> impl Iterator<Item = &String> {
        self.weights.iter().filter_map(|(concept, weight)| {
            let in_criteria = || self.criteria.iter().any(|c| c.concepts.contains(concept));
            (*weight >= WANT_WEIGHT || in_criteria()).then_some(concept)
        })
    }

    /// The story's own word for a concept, for display.
    pub fn word<'a>(&'a self, concept: &'a str) -> &'a str {
        self.words.get(concept).map_or(concept, String::as_str)
    }

    /// Title concepts: what the whole story is about, weak evidence for one criterion.
    pub fn is_topic(&self, concept: &str) -> bool {
        self.weights
            .get(concept)
            .is_some_and(|w| *w >= TITLE_WEIGHT)
    }
}

fn split_words(text: &str) -> Vec<String> {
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

fn stem(word: &str) -> String {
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

/// True for a concept the phrase and synonym tables define: one cairn knows how code spells.
pub(crate) fn recognized(concept: &str) -> bool {
    PHRASES.iter().any(|(_, c)| *c == concept) || SYNONYMS.iter().any(|(c, _)| *c == concept)
}

fn fold(stemmed: String) -> String {
    SYNONYMS
        .iter()
        .find(|(_, stems)| stems.contains(&stemmed.as_str()))
        .map_or(stemmed, |(concept, _)| (*concept).to_string())
}

/// How many words a plain-language query has; None when it holds an identifier or symbols.
pub(crate) fn query_words(query: &str) -> Option<usize> {
    let tokens: Vec<&str> = query.split_whitespace().collect();
    let plain = tokens
        .iter()
        .all(|t| t.chars().all(char::is_alphabetic) && split_words(t).len() == 1);
    (plain && !tokens.is_empty()).then_some(tokens.len())
}

/// The stems a phrase is compared by.
pub(crate) fn phrase_stems(phrase: &str) -> Vec<String> {
    split_words(phrase).iter().map(|w| stem(w)).collect()
}

/// (concept, the words it came from) of prose or code, in text order with repeats; phrases
/// the lexicon knows become the code's concepts and are added to `used`.
fn concept_words(text: &str, lexicon: &Lexicon, used: &mut Vec<TermUse>) -> Vec<(String, String)> {
    let words = split_words(text);
    let stems: Vec<String> = words.iter().map(|w| stem(w)).collect();
    let mut out = Vec::new();
    let mut i = 0;
    'words: while i < words.len() {
        if let Some((rule, len)) = lexicon.match_at(&stems[i..]) {
            let phrase = words[i..i + len].join(" ");
            out.extend(rule.concepts.iter().map(|c| (c.clone(), phrase.clone())));
            if !used.iter().any(|u| u.term == rule.term) {
                used.push(rule.used_as(phrase));
            }
            i += len;
            continue;
        }
        for (run, concept) in PHRASES {
            if words.len() - i >= run.len() && run.iter().zip(&words[i..]).all(|(a, b)| a == b) {
                out.push(((*concept).to_string(), run.join(" ")));
                i += run.len();
                continue 'words;
            }
        }
        let word = &words[i];
        i += 1;
        if word.len() < 2
            || word.chars().all(|c| c.is_ascii_digit())
            || STOPWORDS.contains(&word.as_str())
        {
            continue;
        }
        out.push((fold(stem(word)), word.clone()));
    }
    out
}

/// Concepts of prose or code, in text order with repeats.
pub(crate) fn concepts(text: &str) -> Vec<String> {
    concept_words(text, &Lexicon::default(), &mut Vec::new())
        .into_iter()
        .map(|(c, _)| c)
        .collect()
}

/// Concepts of story or query text, with business terms read as code words.
pub(crate) fn spoken_concepts(text: &str, lexicon: &Lexicon) -> Vec<String> {
    concept_words(text, lexicon, &mut Vec::new())
        .into_iter()
        .map(|(c, _)| c)
        .collect()
}

fn heading(line: &str) -> Option<String> {
    if line.starts_with('#') {
        return Some(line.trim_start_matches('#').trim().to_string());
    }
    let words = line.split_whitespace().count();
    line.strip_suffix(':')
        .filter(|_| words <= 5)
        .map(|h| h.trim().to_string())
}

fn is_criteria_heading(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("acceptance criteria")
        || matches!(lower.as_str(), "criteria" | "acceptance" | "ac" | "acs")
}

/// `AC1: text`, `AC 2 - text`, `ac3) text`: the explicit id and the remainder.
fn explicit_ac(line: &str) -> Option<(String, String)> {
    let lower = line.to_ascii_lowercase();
    let rest = lower.strip_prefix("ac")?;
    let trimmed = rest.trim_start_matches([' ', '-', '#']);
    let digits: String = trimmed.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    let after = &trimmed[digits.len()..];
    let body = after.trim_start_matches([':', '.', ')', '-', ' ']);
    if body.len() == after.len() {
        return None;
    }
    let offset = line.len() - body.len();
    Some((
        format!("AC{}", digits.trim_start_matches('0')),
        line[offset..].trim().to_string(),
    ))
}

fn list_item(line: &str) -> Option<&str> {
    for bullet in ["- [ ] ", "- [x] ", "- ", "* ", "+ "] {
        if let Some(rest) = line.strip_prefix(bullet) {
            return Some(rest.trim());
        }
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 {
        let rest = &line[digits..];
        if let Some(body) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            return Some(body.trim());
        }
    }
    None
}

/// The "I want to ..." clause and the narrative left after dropping the "As a ..." role.
fn want_clause(narrative: &str) -> (String, String) {
    let lower = narrative.to_lowercase();
    for marker in [
        "i want to ",
        "i want ",
        "i need to ",
        "i would like to ",
        "i'd like to ",
    ] {
        if let Some(start) = lower.find(marker) {
            let body = &lower[start + marker.len()..];
            let end = body
                .find(" so that")
                .or_else(|| body.find(['.', ';']))
                .unwrap_or(body.len());
            let rest = format!("{} {}", &lower[..start], &body[end..]);
            let rest = match rest.trim_start().strip_prefix("as a") {
                Some(role) => role
                    .split_once(',')
                    .map_or(String::new(), |(_, r)| r.to_string()),
                None => rest,
            };
            return (body[..end].to_string(), rest);
        }
    }
    (String::new(), lower)
}

/// Parse a story: a `#` heading or first line is the title; criteria come from an
/// "Acceptance criteria" section's list items or `AC<n>` lines anywhere.
pub(crate) fn parse_story(text: &str, lexicon: &Lexicon) -> ParsedStory {
    let mut title = String::new();
    let mut narrative: Vec<&str> = Vec::new();
    let mut items: Vec<(Option<String>, String)> = Vec::new();
    let mut in_criteria = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some((id, body)) = explicit_ac(line) {
            items.push((Some(id), body));
            continue;
        }
        if let Some(head) = heading(line) {
            if is_criteria_heading(&head) {
                in_criteria = true;
                continue;
            }
            if line.starts_with('#') {
                in_criteria = false;
                if title.is_empty() {
                    title = head;
                }
                continue;
            }
        }
        if in_criteria {
            match (list_item(line), items.last_mut()) {
                (Some(item), _) => items.push((None, item.to_string())),
                (None, Some(last)) => {
                    last.1.push(' ');
                    last.1.push_str(line);
                }
                (None, None) => items.push((None, line.to_string())),
            }
        } else {
            narrative.push(line);
        }
    }
    if title.is_empty() {
        title = narrative.first().map(|l| l.to_string()).unwrap_or_default();
    }
    let criteria: Vec<Criterion> = items
        .into_iter()
        .enumerate()
        .map(|(i, (id, text))| Criterion {
            id: id.unwrap_or_else(|| format!("AC{}", i + 1)),
            concepts: spoken_concepts(&text, lexicon),
            text,
        })
        .collect();
    let (want, rest) = want_clause(&narrative.join(" "));
    let mut weights: BTreeMap<String, f64> = BTreeMap::new();
    let mut words: BTreeMap<String, String> = BTreeMap::new();
    let mut terms_used = Vec::new();
    let mut weigh = |text: &str, weight: f64| {
        for (concept, word) in concept_words(text, lexicon, &mut terms_used) {
            words.entry(concept.clone()).or_insert(word);
            let slot = weights.entry(concept).or_insert(0.0);
            *slot = slot.max(weight);
        }
    };
    weigh(&title, TITLE_WEIGHT);
    weigh(&want, WANT_WEIGHT);
    weigh(&rest, OTHER_WEIGHT);
    for criterion in &criteria {
        weigh(&criterion.text, OTHER_WEIGHT);
    }
    ParsedStory {
        title,
        criteria,
        weights,
        words,
        terms_used,
    }
}

/// Symbol-name document frequency per concept: the idf every ranking and verdict uses.
pub(crate) struct Vocabulary {
    pub symbols: usize,
    df: HashMap<String, usize>,
}

impl Vocabulary {
    pub fn load(conn: &Connection) -> Result<Self, rusqlite::Error> {
        let mut stmt = conn.prepare("SELECT name FROM symbols")?;
        let names = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut df: HashMap<String, usize> = HashMap::new();
        let mut symbols = 0;
        for name in names {
            symbols += 1;
            let unique: HashSet<String> = concepts(&name?).into_iter().collect();
            for concept in unique {
                *df.entry(concept).or_insert(0) += 1;
            }
        }
        Ok(Self { symbols, df })
    }

    pub fn df(&self, concept: &str) -> usize {
        self.df.get(concept).copied().unwrap_or(0)
    }

    pub fn idf(&self, concept: &str) -> f64 {
        (1.0 + self.symbols as f64 / (1.0 + self.df(concept) as f64)).ln()
    }

    /// idf scaled to (0, 1]: 1 for a concept no symbol name carries.
    pub fn weight(&self, concept: &str) -> f64 {
        self.idf(concept) / (1.0 + self.symbols as f64).ln().max(f64::EPSILON)
    }

    pub fn names(&self, concept: &str) -> bool {
        self.df(concept) > 0
    }

    pub fn generic(&self, concept: &str) -> bool {
        self.df(concept) as f64 > GENERIC_SHARE * self.symbols as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prose_and_code_meet_on_concepts() {
        assert_eq!(concepts("requireAuth"), ["requir", "auth"]);
        assert_eq!(
            concepts("Only signed-in users can comment."),
            ["auth", "comment"]
        );
        assert_eq!(
            concepts("throw notFound(\"article\");"),
            ["notfound", "articl"]
        );
        assert_eq!(
            concepts("Deleting removes comments"),
            ["delete", "delete", "comment"]
        );
    }

    #[test]
    fn story_sections_split_title_narrative_and_criteria() {
        let story = parse_story(
            "# Delete an article\n\nAs an author, I want to delete my articles so that they vanish.\n\n\
             ## Acceptance criteria\n\n1. Missing articles return not found.\n2. Only the author\n   can delete it.\n",
            &Lexicon::default(),
        );
        assert_eq!(story.title, "Delete an article");
        let ids: Vec<&str> = story.criteria.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["AC1", "AC2"]);
        assert_eq!(story.criteria[1].text, "Only the author can delete it.");
        assert!(story.is_topic("delete"));
        assert!(!story.is_topic("author"));
        assert_eq!(story.weights.get("vanish"), Some(&OTHER_WEIGHT));
        assert_eq!(story.weights.get("articl"), Some(&TITLE_WEIGHT));
        let inline = parse_story(
            "Users can follow writers\nAC1: following yourself is rejected",
            &Lexicon::default(),
        );
        assert_eq!(inline.title, "Users can follow writers");
        assert_eq!(inline.criteria[0].id, "AC1");
        assert!(inline.criteria[0].concepts.contains(&"self".to_string()));
    }
}
