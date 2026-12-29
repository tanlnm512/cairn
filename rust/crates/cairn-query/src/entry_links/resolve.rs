//! Look up what an entry names among the entries and the indexed code.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use rusqlite::Connection;

use super::mentions::{Mention, Named, Source, source_file};
use super::update::{Computed, Obstacle, Unlinked};
use super::{CodeLink, EntryLink};
use crate::tools_km::{Bundle, Concept, entry_kind, normalize_doc_id};

/// Concepts that are no entries; naming one is neither a link nor a miss.
const OTHER_PREFIXES: &[&str] = &["compass/", "wiki/", "terms/", "tasks/"];
const DOCUMENT_ENDINGS: &[&str] = &[".md", ".pdf", ".docx"];
const SYMBOL_ID_LENGTH: usize = 32;

enum Found {
    Entry(String),
    Code {
        kind: &'static str,
        path: String,
        name: String,
        line: Option<i64>,
    },
    Missed(Obstacle),
    Nothing,
}

/// The places of the indexed files or folders, under each spelling that can name them.
#[derive(Default)]
struct Paths {
    places: HashSet<String>,
    exact: HashMap<String, BTreeSet<String>>,
    in_repo: HashMap<String, BTreeSet<String>>,
    last_part: HashMap<String, BTreeSet<String>>,
}

impl Paths {
    fn add(&mut self, place: &str) {
        self.places.insert(place.to_string());
        put(&mut self.exact, place, place);
        put(&mut self.last_part, last_part(place), place);
    }

    fn add_in_repo(&mut self, repo: &str, path: &str, place: &str) {
        self.add(place);
        put(&mut self.exact, path, place);
        put(&mut self.in_repo, &format!("{repo}/{path}"), place);
    }

    fn exact(&self, path: &str) -> Vec<&str> {
        held(&self.exact, path)
    }

    fn in_repo(&self, path: &str) -> Vec<&str> {
        held(&self.in_repo, path)
    }

    /// Places that end with a path which starts at a folder name.
    fn ending(&self, path: &str) -> Vec<&str> {
        if !path.contains('/') {
            return Vec::new();
        }
        let tail = format!("/{path}");
        let mut places = self.named(last_part(path));
        places.retain(|place| place.ends_with(&tail));
        places
    }

    fn named(&self, last: &str) -> Vec<&str> {
        held(&self.last_part, last)
    }
}

fn put(map: &mut HashMap<String, BTreeSet<String>>, spelling: &str, place: &str) {
    let places = map.entry(spelling.to_string()).or_default();
    places.insert(place.to_string());
}

fn held<'a>(map: &'a HashMap<String, BTreeSet<String>>, spelling: &str) -> Vec<&'a str> {
    map.get(spelling)
        .into_iter()
        .flatten()
        .map(String::as_str)
        .collect()
}

type Spelling = for<'a> fn(&'a Paths, &str) -> Vec<&'a str>;

const SPELLINGS: [Spelling; 3] = [Paths::exact, Paths::in_repo, Paths::ending];

#[derive(Clone)]
struct Row {
    place: String,
    qualified: String,
    line: Option<i64>,
    /// The index also holds each file as a module without width, named after the file.
    stands_for_file: bool,
}

/// Where a file lies, seen from the workspace.
pub(super) fn place(repo_path: &str, file: &str) -> String {
    let folder = repo_path.trim_start_matches("./").trim_end_matches('/');
    let file = file.trim_start_matches("./");
    match folder {
        "" | "." => file.to_string(),
        _ => format!("{folder}/{file}"),
    }
}

/// Normalized, `/`-separated and without a leading `/`, so that spellings of one path compare.
fn key(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|last| *last != "..") => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    parts.join("/")
}

fn last_part(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn folders_of(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(|(at, _)| &path[..at])
}

fn dotted(name: &str) -> String {
    name.replace("::", ".")
}

fn ends_at_a_boundary(qualified: &str, wanted: &str) -> bool {
    dotted(qualified)
        .strip_suffix(wanted)
        .is_some_and(|head| head.is_empty() || head.ends_with('.'))
}

/// A file that declares a name is not found a second time as the file of that name.
fn drop_declaring_files(rows: &mut Vec<Row>) {
    let declaring: HashSet<String> = rows
        .iter()
        .filter(|row| !row.stands_for_file)
        .map(|row| row.place.clone())
        .collect();
    rows.retain(|row| !row.stands_for_file || !declaring.contains(&row.place));
}

fn lines(rows: &[Row]) -> usize {
    let lines: HashSet<(&str, Option<i64>)> = rows
        .iter()
        .map(|row| (row.place.as_str(), row.line))
        .collect();
    lines.len()
}

/// Rows for one line of one file are one symbol.
fn one_symbol(mut rows: Vec<Row>) -> Found {
    let count = lines(&rows);
    rows.sort_by(|a, b| (a.qualified.len(), &a.qualified).cmp(&(b.qualified.len(), &b.qualified)));
    match rows.into_iter().next() {
        None => Found::Nothing,
        Some(row) if count == 1 => Found::Code {
            kind: "symbol",
            path: row.place,
            name: row.qualified,
            line: row.line,
        },
        Some(_) => Found::Missed(Obstacle::Symbols(count)),
    }
}

fn one_path(kind: &'static str, places: &[&str]) -> Found {
    match places {
        [place] => Found::Code {
            kind,
            path: place.to_string(),
            name: String::new(),
            line: None,
        },
        _ => Found::Missed(Obstacle::Files(places.len())),
    }
}

fn other_entry(own: &str, target: &str) -> Found {
    if target == own {
        Found::Nothing
    } else {
        Found::Entry(target.to_string())
    }
}

fn is_other_concept(id: &str) -> bool {
    entry_kind(id).is_none() && OTHER_PREFIXES.iter().any(|prefix| id.starts_with(prefix))
}

/// The one entry, apart from `own`, among those imported from a file; None when there is none at all.
fn by_source<'a>(own: &str, ids: impl Iterator<Item = &'a &'a str>) -> Option<Found> {
    let mut others: BTreeSet<&str> = ids.copied().collect();
    if others.is_empty() {
        return None;
    }
    others.remove(own);
    Some(match (others.len(), others.first()) {
        (1, Some(id)) => Found::Entry(id.to_string()),
        (0, _) => Found::Nothing,
        (count, _) => Found::Missed(Obstacle::Entries(count)),
    })
}

/// The entries and the indexed code that names are looked up in.
pub(super) struct Resolver<'a> {
    conn: &'a Connection,
    bundle: &'a Bundle,
    workspaces: Vec<String>,
    entries: HashSet<&'a str>,
    sources: BTreeMap<String, Vec<&'a str>>,
    files: Paths,
    folders: Paths,
    symbols: HashMap<String, Vec<Row>>,
}

impl<'a> Resolver<'a> {
    pub(super) fn new(
        conn: &'a Connection,
        bundle: &'a Bundle,
        workspace: &Path,
        entries: &'a [(String, Concept)],
    ) -> rusqlite::Result<Self> {
        let mut sources: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        for (id, concept) in entries {
            if let Some(source) = source_file(concept) {
                sources.entry(key(source)).or_default().push(id);
            }
        }
        let mut workspaces = vec![key(&workspace.to_string_lossy())];
        if let Ok(real) = workspace.canonicalize() {
            workspaces.push(key(&real.to_string_lossy()));
        }
        let mut resolver = Self {
            conn,
            bundle,
            workspaces,
            entries: entries.iter().map(|(id, _)| id.as_str()).collect(),
            sources,
            files: Paths::default(),
            folders: Paths::default(),
            symbols: HashMap::new(),
        };
        resolver.load_files()?;
        Ok(resolver)
    }

    fn load_files(&mut self) -> rusqlite::Result<()> {
        let mut statement = self.conn.prepare(
            "SELECT f.repo_id, COALESCE(r.path, '.'), f.path \
             FROM files f LEFT JOIN repos r ON r.id = f.repo_id",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let repo: String = row.get(0)?;
            let repo_path: String = row.get(1)?;
            let path: String = row.get(2)?;
            let file = place(&repo_path, &path);
            self.files.add_in_repo(&repo, &path, &file);
            for folder in folders_of(&path) {
                self.folders
                    .add_in_repo(&repo, folder, &place(&repo_path, folder));
            }
            for folder in folders_of(&file) {
                self.folders.add(folder);
            }
        }
        Ok(())
    }

    /// Add the links of one entry, and the names that made none, to `computed`.
    pub(super) fn add_links(
        &mut self,
        id: &str,
        concept: &Concept,
        mentioned: Vec<Mention>,
        computed: &mut Computed,
    ) -> rusqlite::Result<()> {
        let mut entry_links: Vec<EntryLink> = Vec::new();
        let mut code_links: Vec<CodeLink> = Vec::new();
        let mut unlinked: Vec<Unlinked> = Vec::new();
        let mut linked_steps = HashSet::new();
        for mention in mentioned {
            let origin = mention.source.origin().to_string();
            match self.find(id, concept, &mention)? {
                Found::Entry(related_id) => {
                    let relation = mention.source.relation();
                    let known = entry_links
                        .iter()
                        .any(|l| l.related_id == related_id && l.relation == relation);
                    if !known {
                        let accepted =
                            matches!(mention.source, Source::RelatesTo { accepted: true, .. });
                        entry_links.push(EntryLink {
                            doc_id: id.to_string(),
                            related_id,
                            relation: relation.to_string(),
                            kind: if accepted { "inferred" } else { "extracted" }.to_string(),
                            origin,
                        });
                    }
                }
                Found::Code {
                    kind,
                    path,
                    name,
                    line,
                } => {
                    if matches!(mention.source, Source::Step { .. }) {
                        linked_steps.insert(mention.text);
                    }
                    let known = code_links
                        .iter()
                        .any(|l| l.target_kind == kind && l.path == path && l.name == name);
                    if !known {
                        code_links.push(CodeLink {
                            doc_id: id.to_string(),
                            target_kind: kind.to_string(),
                            path,
                            name,
                            line,
                            origin,
                        });
                    }
                }
                Found::Missed(why) => {
                    // A workflow names each step again in its text, where the file is missing.
                    let said_by_a_step =
                        matches!(mention.source, Source::CodeName | Source::Resource(_))
                            && linked_steps.contains(&mention.text);
                    let known = unlinked
                        .iter()
                        .any(|u| u.name == mention.text && u.why == why);
                    if !said_by_a_step && !known {
                        unlinked.push(Unlinked {
                            entry: id.to_string(),
                            declared: matches!(mention.source, Source::RelatesTo { .. }),
                            name: mention.text,
                            why,
                        });
                    }
                }
                Found::Nothing => {}
            }
        }
        entry_links.sort_by(|a, b| (&a.related_id, &a.relation).cmp(&(&b.related_id, &b.relation)));
        code_links.sort_by(|a, b| {
            (&a.target_kind, &a.path, &a.name).cmp(&(&b.target_kind, &b.path, &b.name))
        });
        computed.entry_links.append(&mut entry_links);
        computed.code_links.append(&mut code_links);
        computed.unlinked.append(&mut unlinked);
        Ok(())
    }

    fn find(&mut self, id: &str, concept: &Concept, mention: &Mention) -> rusqlite::Result<Found> {
        let text = mention.text.as_str();
        Ok(match &mention.source {
            Source::RelatesTo { .. } => self.declared(id, text),
            Source::Revision { .. } | Source::EntryId => self.by_id(id, text),
            Source::MarkdownLink => self.markdown_link(id, concept, text),
            Source::Step { file, qualified } => {
                self.symbol_in(text, file.as_deref(), qualified.as_deref())?
            }
            Source::Resource(Named::SymbolIn(file)) => self.symbol_in(text, Some(file), None)?,
            Source::Resource(Named::Symbol) | Source::CodeName => one_symbol(self.rows(text)?),
            Source::Resource(Named::Path) | Source::Path => {
                self.path(text).unwrap_or(Found::Nothing)
            }
        })
    }

    fn by_id(&self, own: &str, text: &str) -> Found {
        let id = text.strip_suffix(".md").unwrap_or(text);
        if self.entries.contains(id) {
            other_entry(own, id)
        } else if is_other_concept(id) {
            Found::Nothing
        } else {
            Found::Missed(Obstacle::NoSuchEntry)
        }
    }

    /// An item of `relates_to`: an entry id, else the source file of an entry.
    fn declared(&self, own: &str, pointer: &str) -> Found {
        let id = normalize_doc_id(self.bundle, pointer);
        if self.entries.contains(id.as_str()) {
            return other_entry(own, &id);
        }
        let bare = key(pointer);
        let exact = by_source(own, self.sources.get(&bare).into_iter().flatten());
        let ending = || {
            let tail = format!("/{bare}");
            let longer = self
                .sources
                .iter()
                .filter(|(path, _)| path.ends_with(&tail));
            by_source(own, longer.flat_map(|(_, ids)| ids))
        };
        exact
            .or_else(ending)
            .unwrap_or_else(|| self.by_id(own, pointer))
    }

    fn markdown_link(&self, own: &str, concept: &Concept, text: &str) -> Found {
        let target = text
            .split('#')
            .next()
            .unwrap_or_default()
            .replace("%20", " ");
        if target.is_empty() {
            return Found::Nothing;
        }
        let found = match source_file(concept) {
            Some(source) => self.beside(own, source, &target),
            None => self.without_source(own, &target),
        };
        found.unwrap_or_else(|| {
            let lower = target.to_ascii_lowercase();
            if DOCUMENT_ENDINGS.iter().any(|end| lower.ends_with(end)) {
                Found::Missed(Obstacle::NoSuchEntry)
            } else {
                Found::Nothing
            }
        })
    }

    /// A target seen from the folder of the source file.
    fn beside(&self, own: &str, source: &str, target: &str) -> Option<Found> {
        let joined = Path::new(source).parent()?.join(target);
        let absolute = joined.is_absolute();
        let joined = key(&joined.to_string_lossy());
        // Sources are absolute or relative to the workspace, depending on the import.
        let (below, mut spellings) = if absolute {
            let below = self
                .workspaces
                .iter()
                .find_map(|workspace| joined.strip_prefix(workspace.as_str())?.strip_prefix('/'));
            (below, Vec::from_iter(below.map(str::to_string)))
        } else {
            let full = self.workspaces.iter().map(|w| format!("{w}/{joined}"));
            (Some(joined.as_str()), full.collect())
        };
        spellings.push(joined.clone());
        let ids = spellings
            .iter()
            .filter_map(|path| self.sources.get(path))
            .flatten();
        if let Some(found) = by_source(own, ids) {
            return Some(found);
        }
        let below = below?;
        let kinds = [("file", &self.files), ("folder", &self.folders)];
        if let Some((kind, _)) = kinds.iter().find(|(_, paths)| paths.places.contains(below)) {
            return Some(one_path(kind, &[below]));
        }
        if absolute {
            return None;
        }
        kinds.iter().find_map(|(kind, paths)| {
            let places = paths.in_repo(below);
            (!places.is_empty()).then(|| one_path(kind, &places))
        })
    }

    fn without_source(&self, own: &str, target: &str) -> Option<Found> {
        let id = target.strip_suffix(".md").unwrap_or(target);
        if self.entries.contains(id) {
            Some(other_entry(own, id))
        } else if is_other_concept(id) {
            Some(Found::Nothing)
        } else {
            self.path(&key(target))
        }
    }

    /// The file or folder a path names; the first spelling that fits decides.
    fn path(&self, path: &str) -> Option<Found> {
        SPELLINGS.iter().find_map(|spelling| {
            [("file", &self.files), ("folder", &self.folders)]
                .into_iter()
                .find_map(|(kind, paths)| {
                    let places = spelling(paths, path);
                    (!places.is_empty()).then(|| one_path(kind, &places))
                })
        })
    }

    /// The files the file part of a step or of `name#file` stands for.
    fn files_of(&self, file: &str) -> Vec<&str> {
        let fit = |file: &str| {
            if !file.contains('/') {
                return self.files.named(file);
            }
            SPELLINGS
                .iter()
                .map(|spelling| spelling(&self.files, file))
                .find(|places| !places.is_empty())
                .unwrap_or_default()
        };
        let file = key(file);
        let places = fit(&file);
        // A flow key ends in a symbol id when two symbols of one file share the name.
        match file.rsplit_once('-') {
            Some((stem, id))
                if places.is_empty()
                    && id.len() == SYMBOL_ID_LENGTH
                    && id.bytes().all(|b| b.is_ascii_hexdigit()) =>
            {
                fit(stem)
            }
            _ => places,
        }
    }

    /// The indexed symbols a code name fits.
    fn rows(&mut self, name: &str) -> rusqlite::Result<Vec<Row>> {
        let wanted = dotted(name);
        let last = wanted.rsplit('.').next().unwrap_or_default();
        if !self.symbols.contains_key(last) {
            // A bare parameter makes SQLite prepare the statement again for every name.
            let mut statement = self.conn.prepare_cached(
                "SELECT COALESCE(r.path, '.'), f.path, \
                 COALESCE(NULLIF(s.qualified_name, ''), s.name), s.line_start, \
                 s.kind IS 'module' AND s.line_end IS 1 AND s.column_end IS 0 \
                 FROM symbols s JOIN files f ON f.id = s.file_id \
                 LEFT JOIN repos r ON r.id = f.repo_id WHERE s.name = +?1",
            )?;
            let rows = statement.query_map([last], |row| {
                Ok(Row {
                    place: place(&row.get::<_, String>(0)?, &row.get::<_, String>(1)?),
                    qualified: row.get(2)?,
                    line: row.get(3)?,
                    stands_for_file: row.get(4)?,
                })
            })?;
            let mut rows = rows.collect::<rusqlite::Result<Vec<Row>>>()?;
            drop_declaring_files(&mut rows);
            self.symbols.insert(last.to_string(), rows);
        }
        let qualified = wanted.contains('.');
        Ok(self.symbols[last]
            .iter()
            .filter(|row| !qualified || ends_at_a_boundary(&row.qualified, &wanted))
            .cloned()
            .collect())
    }

    fn symbol_in(
        &mut self,
        name: &str,
        file: Option<&str>,
        qualified: Option<&str>,
    ) -> rusqlite::Result<Found> {
        let mut rows = self.rows(name)?;
        if let Some(file) = file {
            let files = self.files_of(file);
            rows.retain(|row| files.contains(&row.place.as_str()));
        }
        if let Some(qualified) = qualified
            && lines(&rows) > 1
        {
            let wanted = dotted(qualified);
            let narrowed: Vec<Row> = rows
                .iter()
                .filter(|row| ends_at_a_boundary(&row.qualified, &wanted))
                .cloned()
                .collect();
            if !narrowed.is_empty() {
                rows = narrowed;
            }
        }
        Ok(one_symbol(rows))
    }
}
