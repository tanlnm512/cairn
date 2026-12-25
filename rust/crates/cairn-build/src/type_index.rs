//! Type index: which indexed class or interface a written type name means, its relatives and its methods.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use crate::scanner;

/// Suffixes a module path may leave out, in the order the web parser tries them on disk.
const MODULE_SUFFIXES: [&str; 6] = ["", ".ts", ".tsx", ".d.ts", ".js", ".jsx"];

/// Starts a module path that begins with a repository id, or with a workspace folder outside every
/// repository; no import specifier starts so.
const FROM_WORKSPACE: &str = "//";

/// Starts the root of a stored repository whose folder is unknown. It makes the root a relative
/// path, which no file on disk has here.
const NOT_ON_DISK: &str = "absent:";

pub(crate) const WEB_FILE: &str = "f.language IN ('typescript', 'javascript')";
const BY_PLACE: &str = "f.repo_id, f.path, s.line_start, s.column_start, s.name, s.kind";

/// An indexed class or interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeRef {
    pub id: String,
    pub is_interface: bool,
    pub is_abstract: bool,
}

/// The TypeScript and JavaScript types of a store, read once and answered from memory.
#[derive(Default)]
pub struct TypeIndex {
    layout: Layout,
    files: Vec<SourceFile>,
    file_by_id: HashMap<String, usize>,
    /// The stored files by their path on disk.
    paths: PathTree<usize>,
    /// The file of each module asked for so far, by the folder it was asked from.
    modules: RefCell<HashMap<Folder, HashMap<String, Option<usize>>>>,
    /// In repository, path and line order, so comparing positions compares places.
    types: Vec<TypeDecl>,
    /// Every declaration of a merged type leads to the same entry.
    type_by_id: HashMap<String, usize>,
    types_by_name: HashMap<String, Vec<usize>>,
    members: HashMap<String, NamedMember>,
}

/// Where the workspace and the stored repositories are now, as canonical paths.
#[derive(Default)]
pub(crate) struct Layout {
    repo_roots: HashMap<String, PathBuf>,
    /// The folder that the first part of a stored module path stands for.
    folders: PathTree<PathBuf>,
    /// The other way round.
    places: PathTree<PathBuf>,
}

/// Paths as a tree of names. A walk through it compares numbers, so its cost does not grow with
/// the length of the paths.
struct PathTree<V> {
    names: HashMap<String, usize>,
    /// By folder and name.
    entries: HashMap<(usize, usize), usize>,
    parents: Vec<usize>,
    values: HashMap<usize, V>,
}

/// A folder of the path tree, and how many folders above and including it are in its repository.
type Folder = (usize, usize);

/// The names from some folder to the files a module may mean there, in the order of preference.
struct Way {
    folders: Vec<usize>,
    files: Vec<usize>,
}

impl<V> Default for PathTree<V> {
    fn default() -> Self {
        Self {
            names: HashMap::new(),
            entries: HashMap::new(),
            parents: vec![0],
            values: HashMap::new(),
        }
    }
}

impl<V> PathTree<V> {
    const TOP: usize = 0;

    /// Add a path; of equal ones the first keeps its value.
    fn insert<'n>(&mut self, names: impl Iterator<Item = Cow<'n, str>>, value: V) -> usize {
        let mut at = Self::TOP;
        for name in names {
            let known = self.names.len();
            let name = *self.names.entry(name.into_owned()).or_insert(known);
            let next = self.parents.len();
            let entry = *self.entries.entry((at, name)).or_insert(next);
            if entry == next {
                self.parents.push(at);
            }
            at = entry;
        }
        self.values.entry(at).or_insert(value);
        at
    }

    /// The value of the longest stored path that starts the given one, and its number of names.
    fn longest<'n>(&self, names: impl Iterator<Item = Cow<'n, str>>) -> Option<(usize, &V)> {
        let mut at = Self::TOP;
        let mut found = self.values.get(&at).map(|value| (0, value));
        for (position, name) in names.enumerate() {
            let next = self.names.get(name.as_ref());
            let Some(&next) = next.and_then(|&name| self.entries.get(&(at, name))) else {
                break;
            };
            at = next;
            found = self
                .values
                .get(&at)
                .map(|value| (position + 1, value))
                .or(found);
        }
        found
    }

    /// The path with its longest known start replaced.
    fn rebase(&self, path: &Path) -> Option<PathBuf>
    where
        V: AsRef<Path>,
    {
        let (names, start) = self.longest(names_of(path))?;
        let mut inside = path.components();
        inside.by_ref().take(names).for_each(drop);
        Some(start.as_ref().join(inside.as_path()))
    }

    /// The ways to the files a module of these names may mean; none when no stored path has them.
    fn ways_to(&self, module: &[&str]) -> Vec<Way> {
        let folder = match module {
            [folder @ .., ""] if !folder.is_empty() => folder,
            _ => module,
        };
        let mut index = folder.to_vec();
        index.push("index");
        [module, &index]
            .into_iter()
            .filter_map(|names| {
                let (file, folders) = names.split_last()?;
                let folders = folders
                    .iter()
                    .map(|name| self.names.get(*name).copied())
                    .collect::<Option<Vec<usize>>>()?;
                let files = MODULE_SUFFIXES
                    .iter()
                    .filter_map(|suffix| self.names.get(&format!("{file}{suffix}")).copied())
                    .collect();
                Some(Way { folders, files })
            })
            .filter(|way| !way.files.is_empty())
            .collect()
    }

    fn first_file(&self, folder: usize, ways: &[Way]) -> Option<&V> {
        ways.iter().find_map(|way| {
            let folder = way
                .folders
                .iter()
                .try_fold(folder, |at, &name| self.entries.get(&(at, name)).copied())?;
            way.files
                .iter()
                .find_map(|&name| self.values.get(self.entries.get(&(folder, name))?))
        })
    }
}

fn names_of(path: &Path) -> impl Iterator<Item = Cow<'_, str>> {
    path.components()
        .map(|name| name.as_os_str().to_string_lossy())
}

/// The names in the text of a path, as this system separates them.
fn path_names(text: &str) -> impl DoubleEndedIterator<Item = &str> {
    names_in(text, cfg!(windows))
}

/// In a Unix file name `\` is a character like any other; Windows separates names by it as by `/`.
pub(crate) fn names_in(
    text: &str,
    backslash_separates: bool,
) -> impl DoubleEndedIterator<Item = &str> {
    text.split(move |c| c == '/' || (backslash_separates && c == '\\'))
}

/// Whether an import is a path resolved on Windows, unlike a PHP namespace, which has `\` too.
pub(crate) fn is_windows_path(import: &str) -> bool {
    import.starts_with(r"\\?\")
}

struct SourceFile {
    folder: Folder,
    is_test: bool,
    types: Vec<usize>,
    types_by_name: HashMap<String, Vec<usize>>,
    other_names: HashSet<String>,
}

struct TypeDecl {
    declared: TypeRef,
    file: usize,
    superclass: Option<usize>,
    children: Vec<usize>,
    /// Its place in an order where the classes extending a class directly follow it.
    place: usize,
}

/// The types that declare a member of one name.
#[derive(Default)]
struct NamedMember {
    /// One for each type, in type order.
    declared: Vec<Declared>,
    /// Where in the class order another declaration, or none, becomes the nearest one.
    runs: Vec<(usize, Option<usize>)>,
    has_body: bool,
}

struct Declared {
    owner: usize,
    /// Declared under the id of the type, not under that of another declaration merged into it.
    is_under_type_id: bool,
    member: Member,
}

enum Member {
    Method(String),
    Property(String),
    Abstract,
}

impl Member {
    fn body(&self) -> Option<&str> {
        match self {
            Member::Method(id) | Member::Property(id) => Some(id),
            Member::Abstract => None,
        }
    }
}

impl NamedMember {
    /// The nearest declaration for the class at a place, and the first place where it may change.
    fn nearest(&self, place: usize) -> (Option<usize>, usize) {
        let next = self.runs.partition_point(|&(start, _)| start <= place);
        let nearest = next.checked_sub(1).and_then(|run| self.runs[run].1);
        let end = self.runs.get(next).map_or(usize::MAX, |&(start, _)| start);
        (nearest, end)
    }
}

impl TypeIndex {
    /// Read the index from a store that holds the type-fact tables.
    pub fn build(conn: &Connection, workspace: &str) -> Result<Self, String> {
        let mut index = Self {
            layout: Layout::read(conn, workspace)?,
            ..Self::default()
        };
        index
            .load_files(conn)
            .and_then(|()| index.load_types(conn))
            .and_then(|()| index.load_members(conn))
            .and_then(|()| index.load_abstract_members(conn))
            .and_then(|()| index.load_heritage(conn))
            .map_err(|e| e.to_string())?;
        index.order_members();
        Ok(index)
    }

    /// The type that `name` means in `file_id`: declared there, or in the `module` it is imported from.
    pub fn resolve(
        &self,
        file_id: &str,
        name: &str,
        module: Option<&str>,
        default_import: bool,
    ) -> Option<TypeRef> {
        self.resolve_position(file_id, name, module, default_import)
            .map(|found| self.types[found].declared.clone())
    }

    /// The form in which a store keeps an absolute module path, so that it can move with the
    /// workspace; None for any other module and for a path outside the workspace.
    pub(crate) fn portable_module(&self, module: &str) -> Option<String> {
        self.layout.portable_module(module)
    }

    /// The method that `member` runs on an instance of the class; None when it is abstract or absent.
    pub fn method_run_by(&self, class_id: &str, member: &str) -> Option<String> {
        self.nearest_member(class_id, member)?
            .body()
            .map(str::to_string)
    }

    /// True when the class sees `member` as abstract, with no body nearer in its parent chain.
    pub fn is_abstract_on(&self, class_id: &str, member: &str) -> bool {
        matches!(
            self.nearest_member(class_id, member),
            Some(Member::Abstract)
        )
    }

    fn resolve_position(
        &self,
        file_id: &str,
        name: &str,
        module: Option<&str>,
        default_import: bool,
    ) -> Option<usize> {
        let importer = *self.file_by_id.get(file_id)?;
        let Some(module) = module else {
            return only(self.declared_in(importer, name));
        };
        let file = self.module_file(importer, module)?;
        let declared = self.declared_in(file, name);
        if !declared.is_empty() {
            return only(declared);
        }
        let source = &self.files[file];
        if source.other_names.contains(name) {
            return None;
        }
        if default_import && !source.types.is_empty() {
            return only(&source.types);
        }
        // The file only passes the name on, and the store does not say from where.
        only(self.types_by_name.get(name)?)
    }

    fn declared_in(&self, file: usize, name: &str) -> &[usize] {
        let found = self.files[file].types_by_name.get(name);
        found.map_or(&[], Vec::as_slice)
    }

    fn module_file(&self, importer: usize, module: &str) -> Option<usize> {
        let folder = self.files[importer].folder;
        let known = self
            .modules
            .borrow()
            .get(&folder)
            .and_then(|m| m.get(module).copied());
        known.unwrap_or_else(|| {
            let found = self.find_module(folder, module);
            self.modules
                .borrow_mut()
                .entry(folder)
                .or_default()
                .insert(module.to_string(), found);
            found
        })
    }

    fn find_module(&self, (folder, in_repository): Folder, module: &str) -> Option<usize> {
        if let Some(path) = self.layout.locate(module) {
            let text = path.to_string_lossy();
            let ways = self.paths.ways_to(&path_names(&text).collect::<Vec<_>>());
            return self
                .paths
                .first_file(PathTree::<usize>::TOP, &ways)
                .copied();
        }
        if module.starts_with(['.', '@']) || !module.contains('/') {
            return None;
        }
        let ways = self.paths.ways_to(&path_names(module).collect::<Vec<_>>());
        if ways.is_empty() {
            return None;
        }
        std::iter::successors(Some(folder), |&folder| Some(self.paths.parents[folder]))
            .take(in_repository)
            .find_map(|folder| self.paths.first_file(folder, &ways))
            .copied()
    }

    fn nearest_member(&self, class_id: &str, member: &str) -> Option<&Member> {
        let class = &self.types[*self.type_by_id.get(class_id)?];
        let named = self.members.get(member)?;
        named
            .nearest(class.place)
            .0
            .map(|found| &named.declared[found].member)
    }

    fn load_files(&mut self, conn: &Connection) -> rusqlite::Result<()> {
        let mut stmt = conn.prepare(&format!(
            "SELECT f.id, f.repo_id, f.path FROM files f WHERE {WEB_FILE} ORDER BY f.repo_id, f.path"
        ))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let repo_root = self
                .layout
                .repo_roots
                .get(&row.get::<_, String>(1)?)
                .cloned()
                .unwrap_or_default();
            let path = repo_root.join(row.get::<_, String>(2)?);
            let position = self.files.len();
            self.file_by_id.insert(row.get(0)?, position);
            let text = path.to_string_lossy();
            let entry = self
                .paths
                .insert(path_names(&text).map(Cow::from), position);
            let inside = path.strip_prefix(&repo_root).ok();
            let in_repository = inside.map_or(0, |inside| inside.components().count());
            self.files.push(SourceFile {
                folder: (self.paths.parents[entry], in_repository),
                is_test: inside.is_some_and(is_test_path),
                types: Vec::new(),
                types_by_name: HashMap::new(),
                other_names: HashSet::new(),
            });
        }
        Ok(())
    }

    fn load_types(&mut self, conn: &Connection) -> rusqlite::Result<()> {
        let mut stmt = conn.prepare(&format!(
            "SELECT s.id, s.file_id, s.name, COALESCE(s.qualified_name, s.name), s.kind, s.modifiers
             FROM symbols s JOIN files f ON f.id = s.file_id
             WHERE {WEB_FILE} AND s.kind NOT IN ('module', 'method', 'property')
             ORDER BY {BY_PLACE}"
        ))?;
        let mut declarations = Vec::new();
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let file = self.file_by_id[&row.get::<_, String>(1)?];
            let name: String = row.get(2)?;
            let kind: String = row.get(4)?;
            if kind != "class" && kind != "interface" {
                self.files[file].other_names.insert(name);
                continue;
            }
            let modifiers: Option<String> = row.get(5)?;
            declarations.push(Declaration {
                scope: (file, row.get(3)?),
                name,
                declared: TypeRef {
                    id: row.get(0)?,
                    is_interface: kind == "interface",
                    is_abstract: has_modifier(modifiers.as_deref(), "abstract"),
                },
            });
        }
        self.add_types(declarations);
        Ok(())
    }

    /// Interfaces that share a scope and name with a class or another interface are one type.
    fn add_types(&mut self, declarations: Vec<Declaration>) {
        let class_scopes: HashSet<_> = declarations
            .iter()
            .filter(|d| !d.declared.is_interface)
            .map(|d| d.scope.clone())
            .collect();
        let mut position_of: HashMap<(usize, String), usize> = HashMap::new();
        let mut merged = Vec::new();
        for Declaration {
            scope,
            name,
            declared,
        } in declarations
        {
            let joins_another = class_scopes.contains(&scope) || position_of.contains_key(&scope);
            if declared.is_interface && joins_another {
                merged.push((declared.id, scope));
                continue;
            }
            let position = self.types.len();
            self.type_by_id.insert(declared.id.clone(), position);
            let file = scope.0;
            let source = &mut self.files[file];
            source.types.push(position);
            for by_name in [&mut source.types_by_name, &mut self.types_by_name] {
                by_name.entry(name.clone()).or_default().push(position);
            }
            position_of.entry(scope).or_insert(position);
            self.types.push(TypeDecl {
                declared,
                file,
                superclass: None,
                children: Vec::new(),
                place: 0,
            });
        }
        for (id, scope) in merged {
            self.type_by_id.insert(id, position_of[&scope]);
        }
    }

    fn load_members(&mut self, conn: &Connection) -> rusqlite::Result<()> {
        let mut stmt = conn.prepare(&format!(
            "SELECT e.source_id, s.id, s.name, s.kind, s.modifiers
             FROM edges e JOIN symbols s ON s.id = e.target_id JOIN files f ON f.id = s.file_id
             WHERE e.kind = 'contains' AND s.kind IN ('method', 'property') AND {WEB_FILE}
             ORDER BY {BY_PLACE}"
        ))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let declaration: String = row.get(0)?;
            let Some(&owner) = self.type_by_id.get(&declaration) else {
                continue;
            };
            let modifiers: Option<String> = row.get(4)?;
            if has_modifier(modifiers.as_deref(), "static") {
                continue;
            }
            let id = row.get(1)?;
            let member = if has_modifier(modifiers.as_deref(), "abstract") {
                Member::Abstract
            } else if row.get::<_, String>(3)? == "method" {
                Member::Method(id)
            } else {
                Member::Property(id)
            };
            let is_under_type_id = self.types[owner].declared.id == declaration;
            let named = self.members.entry(row.get(2)?).or_default();
            named.declared.push(Declared {
                owner,
                is_under_type_id,
                member,
            });
        }
        Ok(())
    }

    fn load_abstract_members(&mut self, conn: &Connection) -> rusqlite::Result<()> {
        let mut stmt = conn.prepare(
            "SELECT source_id, member FROM type_facts WHERE kind = 'abstract' AND member IS NOT NULL",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            if let Some(&owner) = self.type_by_id.get(&row.get::<_, String>(0)?) {
                let named = self.members.entry(row.get(1)?).or_default();
                named.declared.push(Declared {
                    owner,
                    is_under_type_id: true,
                    member: Member::Abstract,
                });
            }
        }
        Ok(())
    }

    fn load_heritage(&mut self, conn: &Connection) -> rusqlite::Result<()> {
        let mut stmt = conn.prepare(
            "SELECT t.source_id, s.file_id, t.type_name, t.module, t.default_import,
                    t.kind = 'extends' AND s.kind = 'class'
             FROM type_facts t JOIN symbols s ON s.id = t.source_id
             WHERE t.kind IN ('extends', 'implements') AND t.type_name IS NOT NULL
             ORDER BY t.line, t.column, t.type_name, t.module",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let Some(&child) = self.type_by_id.get(&row.get::<_, String>(0)?) else {
                continue;
            };
            let module: Option<String> = row.get(3)?;
            let Some(parent) = self.resolve_position(
                &row.get::<_, String>(1)?,
                &row.get::<_, String>(2)?,
                module.as_deref(),
                row.get(4)?,
            ) else {
                continue;
            };
            self.types[parent].children.push(child);
            let extends_class = row.get(5)? && !self.types[parent].declared.is_interface;
            if extends_class && self.types[child].superclass.is_none() {
                self.types[child].superclass = Some(parent);
            }
        }
        Ok(())
    }

    /// Settle what each type declares and which declaration is nearest for every class, so that
    /// no lookup climbs the parent chain.
    fn order_members(&mut self) {
        let order = ClassOrder::of(&self.types);
        for (class, span) in self.types.iter_mut().zip(&order.spans) {
            class.place = span.start;
        }
        for named in self.members.values_mut() {
            // A method goes before a property, else the first in the file counts.
            named
                .declared
                .sort_by_key(|d| (d.owner, !matches!(d.member, Member::Method(_))));
            named.declared.dedup_by_key(|d| d.owner);
            named.has_body = named.declared.iter().any(|d| d.member.body().is_some());
            named.runs = order.runs(&named.declared);
        }
    }
}

/// The classes in an order where all classes below a class directly follow it.
struct ClassOrder {
    /// The places of each class and the classes below it.
    spans: Vec<Range<usize>>,
    /// The second span of a class in an `extends` cycle.
    repeated: HashMap<usize, Range<usize>>,
}

impl ClassOrder {
    fn of(types: &[TypeDecl]) -> Self {
        let mut parents: Vec<Option<usize>> = types.iter().map(|class| class.superclass).collect();
        let mut repeats: HashMap<usize, usize> = HashMap::new();
        for cycle in cycles(&parents) {
            // Every class of a cycle sees all the others: above its last class the cycle is
            // repeated once.
            let first_repeat = parents.len();
            for (offset, &class) in cycle[..cycle.len() - 1].iter().enumerate() {
                repeats.insert(class, first_repeat + offset);
                parents.push(Some(first_repeat + offset + 1));
            }
            let above_last = (cycle.len() > 1).then_some(first_repeat);
            parents[cycle[cycle.len() - 1]] = above_last;
            if above_last.is_some() {
                *parents.last_mut().expect("a repeated class") = None;
            }
        }

        let mut below: Vec<Vec<usize>> = vec![Vec::new(); parents.len()];
        let mut pending = Vec::new();
        for (class, parent) in parents.iter().enumerate() {
            match parent {
                Some(parent) => below[*parent].push(class),
                None => pending.push(class),
            }
        }
        let mut order = Vec::with_capacity(parents.len());
        let mut spans = vec![0..0; parents.len()];
        while let Some(class) = pending.pop() {
            spans[class] = order.len()..order.len() + 1;
            order.push(class);
            pending.append(&mut below[class]);
        }
        for &class in order.iter().rev() {
            if let Some(parent) = parents[class] {
                spans[parent].end = spans[parent].end.max(spans[class].end);
            }
        }
        let repeated = repeats
            .into_iter()
            .map(|(class, repeat)| (class, spans[repeat].clone()))
            .collect();
        spans.truncate(types.len());
        Self { spans, repeated }
    }

    fn runs(&self, declared: &[Declared]) -> Vec<(usize, Option<usize>)> {
        let mut spans: Vec<(&Range<usize>, usize)> = declared
            .iter()
            .enumerate()
            .flat_map(|(position, declared)| {
                let repeated = self.repeated.get(&declared.owner);
                std::iter::once(&self.spans[declared.owner])
                    .chain(repeated)
                    .map(move |span| (span, position))
            })
            .collect();
        spans.sort_unstable_by_key(|(span, _)| span.start);

        let mut runs = Vec::with_capacity(spans.len() * 2);
        let mut around: Vec<(usize, usize)> = Vec::new();
        let leave_until = |place, around: &mut Vec<(usize, usize)>, runs: &mut Vec<_>| {
            while let Some(&(end, _)) = around.last().filter(|(end, _)| *end <= place) {
                around.pop();
                runs.push((end, around.last().map(|&(_, outer)| outer)));
            }
        };
        for (span, position) in spans {
            leave_until(span.start, &mut around, &mut runs);
            runs.push((span.start, Some(position)));
            around.push((span.end, position));
        }
        leave_until(usize::MAX, &mut around, &mut runs);
        runs
    }
}

/// The cycles among the parents, each from one of its classes upwards.
fn cycles(parents: &[Option<usize>]) -> Vec<Vec<usize>> {
    let mut walk_of: Vec<Option<usize>> = vec![None; parents.len()];
    let mut found = Vec::new();
    for start in 0..parents.len() {
        let mut path = Vec::new();
        let mut next = Some(start);
        while let Some(class) = next.filter(|&class| walk_of[class].is_none()) {
            walk_of[class] = Some(start);
            path.push(class);
            next = parents[class];
        }
        if let Some(met) = next.filter(|&class| walk_of[class] == Some(start)) {
            let entry = path.iter().position(|&class| class == met);
            found.extend(entry.map(|entry| path.split_off(entry)));
        }
    }
    found
}

/// Whether readers mark an implementation in this file as a test one; the rule is theirs.
fn is_test_path(path: &Path) -> bool {
    const TEST_FOLDERS: [&str; 4] = ["/test/", "/tests/", "/__tests__/", "/spec/"];
    const TEST_SUFFIXES: [&str; 4] = [".spec.ts", ".spec.js", ".test.ts", ".test.js"];
    let path = path.to_string_lossy().replace('\\', "/");
    let name = path.rsplit('/').next().unwrap_or_default();
    name.starts_with("test_")
        || TEST_FOLDERS
            .iter()
            .chain(&TEST_SUFFIXES)
            .any(|mark| path.contains(mark))
}

/// A method that a call on an abstract type may run, and the class to name for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Implementation<'t> {
    pub method_id: &'t str,
    pub class_id: &'t str,
}

/// Finds implementations without a look at every class for every name.
pub(crate) struct Implementations<'t> {
    types: &'t TypeIndex,
    families: HashMap<usize, Family>,
    kept_classes: usize,
    /// The last walk that reached each type.
    reached_by: Vec<usize>,
    walks: usize,
}

/// The classes below a type.
struct Family {
    /// Their places in the class order, ascending.
    places: Vec<usize>,
    first: Smallest,
    first_outside_tests: Smallest,
}

impl<'t> Implementations<'t> {
    /// Families of nested types overlap, so all of them together have no useful bound.
    const MOST_KEPT_CLASSES: usize = 1 << 20;

    pub(crate) fn new(types: &'t TypeIndex) -> Self {
        Self {
            types,
            families: HashMap::new(),
            kept_classes: 0,
            reached_by: vec![0; types.types.len()],
            walks: 0,
        }
    }

    /// Each method an implementation of the type runs for `member`, once: the type's own body, then
    /// by the first class that runs it.
    pub(crate) fn of(&mut self, type_id: &str, member: &str) -> Vec<Implementation<'t>> {
        let types = self.types;
        let Some(&root) = types.type_by_id.get(type_id) else {
            return Vec::new();
        };
        let Some(named) = types.members.get(member).filter(|named| named.has_body) else {
            return Vec::new();
        };
        let family = self.family(root);

        let own_body = named.nearest(types.types[root].place).0.filter(|&found| {
            let declared = &named.declared[found];
            declared.owner == root && declared.is_under_type_id && declared.member.body().is_some()
        });
        let mut members_running: HashMap<usize, Vec<Range<usize>>> =
            own_body.map(|own| (own, Vec::new())).into_iter().collect();
        let mut at = 0;
        while let Some(&place) = family.places.get(at) {
            let (nearest, end) = named.nearest(place);
            let past = at + family.places[at..].partition_point(|&place| place < end);
            if let Some(found) = nearest.filter(|&n| named.declared[n].member.body().is_some()) {
                members_running.entry(found).or_default().push(at..past);
            }
            at = past;
        }

        let mut found: Vec<(Option<usize>, Implementation)> = members_running
            .into_iter()
            .filter_map(|(position, members)| {
                let declared = &named.declared[position];
                let first = if own_body == Some(position) {
                    None
                } else {
                    Some(family.first.of_all(&members)?)
                };
                let implementation = Implementation {
                    method_id: declared.member.body()?,
                    class_id: types.class_to_name(family, declared, first, &members),
                };
                Some((first, implementation))
            })
            .collect();
        found.sort_unstable_by_key(|(first, _)| *first);
        found.into_iter().map(|(_, found)| found).collect()
    }

    fn family(&mut self, root: usize) -> &Family {
        if !self.families.contains_key(&root) {
            let classes = self.classes_below(root);
            if self.kept_classes + classes.len() > Self::MOST_KEPT_CLASSES {
                self.families.clear();
                self.kept_classes = 0;
            }
            self.kept_classes += classes.len();
            self.families.insert(root, self.types.family_of(classes));
        }
        &self.families[&root]
    }

    /// The classes below a type, direct or through other types, in no order.
    fn classes_below(&mut self, root: usize) -> Vec<usize> {
        self.walks += 1;
        self.reached_by[root] = self.walks;
        let mut pending = vec![root];
        let mut classes = Vec::new();
        while let Some(parent) = pending.pop() {
            for &child in &self.types.types[parent].children {
                if std::mem::replace(&mut self.reached_by[child], self.walks) == self.walks {
                    continue;
                }
                pending.push(child);
                if !self.types.types[child].declared.is_interface {
                    classes.push(child);
                }
            }
        }
        classes
    }
}

impl TypeIndex {
    fn family_of(&self, mut classes: Vec<usize>) -> Family {
        classes.sort_unstable_by_key(|&class| self.types[class].place);
        let outside_tests = |&class: &usize| Some(class).filter(|&class| !self.is_in_test(class));
        Family {
            places: classes
                .iter()
                .map(|&class| self.types[class].place)
                .collect(),
            first: Smallest::new(classes.iter().copied().map(Some)),
            first_outside_tests: Smallest::new(classes.iter().map(outside_tests)),
        }
    }

    fn is_in_test(&self, class: usize) -> bool {
        self.files[self.types[class].file].is_test
    }

    /// The class that declares the method if it is one of the family, else the first that runs it;
    /// for one in a test file the next that is not in one. `first` is None for the type's own body.
    fn class_to_name(
        &self,
        family: &Family,
        declared: &Declared,
        first: Option<usize>,
        members: &[Range<usize>],
    ) -> &str {
        let index_of = |class: usize| family.places.binary_search(&self.types[class].place).ok();
        let is_known = declared.is_under_type_id && index_of(declared.owner).is_some();
        let named = first.filter(|_| !is_known).unwrap_or(declared.owner);
        let next_outside_tests = || {
            let skipped = first.and_then(index_of);
            let others: Vec<Range<usize>> = members
                .iter()
                .flat_map(|run| match skipped.filter(|index| run.contains(index)) {
                    Some(index) => [run.start..index, index + 1..run.end],
                    None => [run.clone(), run.end..run.end],
                })
                .collect();
            family.first_outside_tests.of_all(&others)
        };
        let class = Some(named)
            .filter(|&class| self.is_in_test(class))
            .and_then(|_| next_outside_tests())
            .unwrap_or(named);
        &self.types[class].declared.id
    }
}

/// Answers the smallest number in a range of a list; None in the list counts as larger than all.
struct Smallest(Vec<usize>);

impl Smallest {
    fn new(numbers: impl Iterator<Item = Option<usize>>) -> Self {
        let leaves: Vec<usize> = numbers.map(|n| n.unwrap_or(usize::MAX)).collect();
        let count = leaves.len();
        let mut tree = vec![usize::MAX; count];
        tree.extend(leaves);
        for node in (1..count).rev() {
            tree[node] = tree[2 * node].min(tree[2 * node + 1]);
        }
        Self(tree)
    }

    fn of(&self, range: &Range<usize>) -> usize {
        let count = self.0.len() / 2;
        let (mut from, mut to) = (range.start + count, range.end + count);
        let mut smallest = usize::MAX;
        while from < to {
            if from % 2 == 1 {
                smallest = smallest.min(self.0[from]);
                from += 1;
            }
            if to % 2 == 1 {
                to -= 1;
                smallest = smallest.min(self.0[to]);
            }
            from /= 2;
            to /= 2;
        }
        smallest
    }

    fn of_all(&self, ranges: &[Range<usize>]) -> Option<usize> {
        let smallest = ranges.iter().map(|range| self.of(range)).min();
        smallest.filter(|&smallest| smallest != usize::MAX)
    }
}

struct Declaration {
    scope: (usize, String),
    name: String,
    declared: TypeRef,
}

fn only(found: &[usize]) -> Option<usize> {
    match found {
        [one] => Some(*one),
        _ => None,
    }
}

fn has_modifier(modifiers: Option<&str>, wanted: &str) -> bool {
    modifiers
        .filter(|json| json.contains(wanted))
        .and_then(|json| serde_json::from_str::<Vec<String>>(json).ok())
        .is_some_and(|modifiers| modifiers.iter().any(|m| m == wanted))
}

impl Layout {
    pub(crate) fn read(conn: &Connection, workspace: &str) -> Result<Self, String> {
        let stored: HashSet<String> = conn
            .prepare("SELECT DISTINCT repo_id FROM files")
            .and_then(|mut stmt| stmt.query_map([], |row| row.get(0))?.collect())
            .map_err(|e| e.to_string())?;
        let canonical = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let records = scanner::discover_repo_records(workspace)?;
        let is_repository = records.iter().any(|r| r.path == Path::new(workspace));
        let opened = canonical(Path::new(workspace));
        let around_repositories = (!is_repository).then_some(opened.as_path());
        // An opened repository may import from one beside it.
        let beside_opened = opened.parent().filter(|_| is_repository);

        let mut repo_roots: HashMap<String, PathBuf> = HashMap::new();
        for record in records {
            let root = canonical(&record.path);
            // Sync files a repository under its legacy id when the store holds only that one. Beside
            // the scanned id, a legacy id may be another repository.
            let id = Some(&record.repo_id)
                .filter(|id| !stored.contains(*id))
                .and_then(|id| scanner::legacy_repo_id(workspace, id))
                .filter(|legacy| stored.contains(legacy))
                .unwrap_or(record.repo_id);
            repo_roots.insert(id, root);
        }
        let unlisted: Vec<(String, PathBuf)> = stored
            .iter()
            .filter(|repo| !repo_roots.contains_key(*repo))
            .map(|repo| {
                let folder = around_repositories
                    .or(beside_opened.filter(|folder| folder.join(repo).join(".git").is_dir()));
                (repo.clone(), unlisted_root(repo, &repo_roots, folder))
            })
            .collect();
        repo_roots.extend(unlisted);

        let mut places: Vec<(PathBuf, PathBuf)> = repo_roots
            .iter()
            .map(|(repo, root)| (PathBuf::from(repo), root.clone()))
            .collect();
        places.sort();
        places.extend(around_repositories.map(|folder| (PathBuf::new(), folder.to_path_buf())));
        let mut layout = Self {
            repo_roots,
            ..Self::default()
        };
        for (place, folder) in places {
            layout.places.insert(names_of(&folder), place.clone());
            layout.folders.insert(names_of(&place), folder);
        }
        Ok(layout)
    }

    pub(crate) fn portable_module(&self, module: &str) -> Option<String> {
        if !is_machine_path(module) {
            return None;
        }
        let path = self
            .places
            .rebase(Path::new(module))?
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/");
        Some(format!("{FROM_WORKSPACE}{path}"))
    }

    pub(crate) fn locate(&self, module: &str) -> Option<PathBuf> {
        if let Some(path) = module.strip_prefix(FROM_WORKSPACE) {
            return self.folders.rebase(Path::new(path));
        }
        is_machine_path(module).then(|| PathBuf::from(module))
    }
}

/// The folder of a stored repository that the workspace does not list, or a root of its own when
/// that folder is unknown.
fn unlisted_root(repo: &str, listed: &HashMap<String, PathBuf>, beside: Option<&Path>) -> PathBuf {
    let in_listed = listed
        .iter()
        .filter_map(|(id, root)| Some((repo.strip_prefix(id)?.strip_prefix('/')?, root.as_path())))
        .min_by_key(|(inside, _)| inside.len());
    let beside_listed = beside
        .filter(|_| !repo.is_empty() && !repo.starts_with('/'))
        .map(|folder| (repo, folder));
    in_listed
        .or(beside_listed)
        .map(|(inside, folder)| folder.join(inside))
        // A link may lead to the files of another repository.
        .filter(|root| root.canonicalize().map_or(true, |real| real == *root))
        .unwrap_or_else(|| PathBuf::from(format!("{NOT_ON_DISK}{repo}")))
}

pub(crate) fn is_machine_path(module: &str) -> bool {
    Path::new(module).is_absolute() && !module.starts_with(FROM_WORKSPACE)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    /// Label and modifiers in line order; a label is "path kind Type" or "path kind Type.member".
    const SYMBOLS: &[(&str, &str)] = &[
        ("app/src/orders/order.repo.ts interface OrderRepo", ""),
        ("app/src/orders/order.repo.ts type OrderId", ""),
        ("app/src/orders/sql.repo.ts class BaseRepo", "abstract"),
        ("app/src/orders/sql.repo.ts method BaseRepo.save", ""),
        ("app/src/orders/sql.repo.ts method BaseRepo.close", ""),
        ("app/src/orders/sql.repo.ts class SqlRepo", ""),
        ("app/src/orders/sql.repo.ts method SqlRepo.close", "static"),
        ("app/src/orders/sql.repo.ts property SqlRepo.find", ""),
        ("app/src/orders/sql.repo.ts property SqlRepo.count", ""),
        ("app/src/orders/sql.repo.ts method SqlRepo.count", ""),
        ("app/src/orders/audited.repo.ts interface AuditedRepo", ""),
        ("app/src/orders/audited.repo.ts class MemoryRepo", ""),
        ("app/src/orders/audited.repo.ts class FileRepo", ""),
        ("app/src/orders/audited.repo.ts interface FileRepo", ""),
        ("app/src/csv/formatter.ts class Formatter", ""),
        ("app/src/json/formatter.ts class Formatter", ""),
        ("app/src/shared/clock.ts class Clock", ""),
        ("app/src/shared/index.ts variable VERSION", ""),
        ("app/src/shared/twins.ts class Twin", ""),
        ("app/src/shared/twins.ts class Twin", ""),
        ("app/src/shared/types.d.ts interface Options", ""),
        ("app/src/rules/rule.ts class Rule", "abstract"),
        ("app/src/rules/rule.ts property Rule.limit", "abstract"),
        ("app/src/rules/rule.ts class StrictRule", ""),
        ("app/src/rules/rule.ts method StrictRule.check", ""),
        ("app/src/rules/rule.ts class LooseRule", "abstract"),
        ("app/src/rules/loop.ts class Ping", ""),
        ("app/src/rules/loop.ts class Pong", ""),
        ("app/src/rules/loop.ts class Outside", ""),
        ("app/tools/clock.py class Clock", ""),
        ("lib/src/remote.repo.ts class RemoteRepo", ""),
    ];

    /// Kind, owner, abstract member, written type, module; "$" stands for the workspace.
    const FACTS: &[(&str, &str, &str, &str, &str)] = &[
        (
            "implements",
            "app/src/orders/sql.repo.ts class BaseRepo",
            "",
            "OrderRepo",
            "$/app/src/orders/order.repo",
        ),
        (
            "extends",
            "app/src/orders/sql.repo.ts class SqlRepo",
            "",
            "BaseRepo",
            "",
        ),
        (
            "extends",
            "app/src/orders/audited.repo.ts interface AuditedRepo",
            "",
            "OrderRepo",
            "$/app/src/orders/order.repo",
        ),
        (
            "implements",
            "app/src/orders/audited.repo.ts class MemoryRepo",
            "",
            "AuditedRepo",
            "",
        ),
        (
            "extends",
            "app/src/orders/audited.repo.ts interface FileRepo",
            "",
            "AuditedRepo",
            "",
        ),
        (
            "implements",
            "lib/src/remote.repo.ts class RemoteRepo",
            "",
            "OrderRepo",
            "$/app/src/orders/order.repo",
        ),
        (
            "abstract",
            "app/src/rules/rule.ts class Rule",
            "check",
            "",
            "",
        ),
        (
            "extends",
            "app/src/rules/rule.ts class StrictRule",
            "",
            "Rule",
            "",
        ),
        (
            "extends",
            "app/src/rules/rule.ts class LooseRule",
            "",
            "StrictRule",
            "",
        ),
        (
            "abstract",
            "app/src/rules/rule.ts class LooseRule",
            "check",
            "",
            "",
        ),
        (
            "extends",
            "app/src/rules/loop.ts class Ping",
            "",
            "Pong",
            "",
        ),
        (
            "extends",
            "app/src/rules/loop.ts class Pong",
            "",
            "Ping",
            "",
        ),
        (
            "extends",
            "app/src/rules/loop.ts class Outside",
            "",
            "SqlRepo",
            "typeorm",
        ),
    ];

    struct Store {
        index: TypeIndex,
        root: String,
        ids: Vec<(String, String)>,
        _dir: tempfile::TempDir,
    }

    impl Store {
        /// The same rows with ids and insertion order ascending or descending.
        fn new(descending: bool) -> Self {
            let dir = tempfile::tempdir().expect("temp dir");
            let root = dir.path().canonicalize().expect("canonical root");
            let conn = Connection::open_in_memory().expect("store");
            cairn_store::schema::apply_schema(&conn).expect("schema");
            cairn_store::schema::create_type_links(&conn).expect("type links");
            for repo in ["app", "lib"] {
                std::fs::create_dir(root.join(repo)).expect("repo dir");
                conn.execute(
                    "INSERT INTO repos (id, name, path) VALUES (?1, ?1, ?1)",
                    [repo],
                )
                .expect("repo");
            }

            let id_of = |position: usize| {
                let number = if descending {
                    900 - position
                } else {
                    100 + position
                };
                format!("s{number}")
            };
            let ids: Vec<(String, String)> = SYMBOLS
                .iter()
                .enumerate()
                .map(|(position, (label, _))| (label.to_string(), id_of(position)))
                .collect();
            let mut order: Vec<usize> = (0..SYMBOLS.len()).collect();
            if descending {
                order.reverse();
            }
            for &position in &order {
                let (label, modifiers) = SYMBOLS[position];
                let [path, kind, name] = label.splitn(3, ' ').collect::<Vec<_>>()[..] else {
                    panic!("bad label {label}");
                };
                let (repo, file) = path.split_once('/').expect("repo path");
                let language = if file.ends_with(".py") {
                    "python"
                } else {
                    "typescript"
                };
                conn.execute(
                    "INSERT OR IGNORE INTO files (id, repo_id, path, language) VALUES (?1, ?2, ?3, ?4)",
                    [path, repo, file, language],
                )
                .expect("file");
                let modifiers: Vec<&str> = modifiers.split_whitespace().collect();
                conn.execute(
                    "INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start,
                       column_start, modifiers) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7)",
                    rusqlite::params![
                        id_of(position),
                        path,
                        name.rsplit('.').next(),
                        format!("stem.{name}"),
                        kind,
                        position as i64,
                        serde_json::to_string(&modifiers).expect("modifiers"),
                    ],
                )
                .expect("symbol");
            }
            for &position in &order {
                let label = SYMBOLS[position].0;
                let Some((owner, _)) = label
                    .rsplit_once('.')
                    .filter(|_| label.contains(" method ") || label.contains(" property "))
                else {
                    continue;
                };
                let owner = owner
                    .replace(" method ", " class ")
                    .replace(" property ", " class ");
                conn.execute(
                    "INSERT INTO edges (id, source_id, target_id, kind) VALUES (?1, ?2, ?1, 'contains')",
                    [&id_of(position), id_in(&ids, &owner)],
                )
                .expect("contains edge");
            }
            let mut facts: Vec<_> = FACTS.iter().collect();
            if descending {
                facts.reverse();
            }
            let root = root.to_string_lossy().into_owned();
            for (kind, owner, member, type_name, module) in facts {
                conn.execute(
                    "INSERT INTO type_facts VALUES (?1, ?2, NULL, 1, 0, NULLIF(?3, ''),
                       NULLIF(?4, ''), NULLIF(?5, ''), 0, 0)",
                    [
                        kind,
                        id_in(&ids, owner),
                        member,
                        type_name,
                        &module.replace('$', &root),
                    ],
                )
                .expect("fact");
            }
            let index = TypeIndex::build(&conn, &root).expect("index");
            Self {
                index,
                root,
                ids,
                _dir: dir,
            }
        }

        fn id(&self, label: &str) -> &str {
            id_in(&self.ids, label)
        }

        fn label(&self, id: &str) -> &str {
            let found = self.ids.iter().find(|(_, known)| known == id);
            &found.expect("known id").0
        }

        fn resolve(&self, importer: &str, name: &str, module: &str, default: bool) -> Option<&str> {
            let module = module.replace('$', &self.root);
            let module = Some(module.as_str()).filter(|module| !module.is_empty());
            let found = self.index.resolve(importer, name, module, default)?;
            Some(self.label(&found.id))
        }

        fn method_run_by(&self, class: &str, member: &str) -> Option<&str> {
            let method = self.index.method_run_by(self.id(class), member)?;
            Some(self.label(&method))
        }

        fn descendants(&self, label: &str) -> Vec<&str> {
            let root = self.index.type_by_id[self.id(label)];
            let mut classes = Implementations::new(&self.index).classes_below(root);
            classes.sort_unstable();
            let ids = classes
                .iter()
                .map(|&class| &self.index.types[class].declared.id);
            ids.map(|id| self.label(id)).collect()
        }
    }

    fn id_in<'a>(ids: &'a [(String, String)], label: &str) -> &'a str {
        let found = ids.iter().find(|(known, _)| known == label);
        &found.unwrap_or_else(|| panic!("no symbol {label}")).1
    }

    fn in_both_id_orders(check: impl Fn(&Store)) {
        for descending in [false, true] {
            check(&Store::new(descending));
        }
    }

    #[test]
    fn a_written_name_means_the_type_its_file_or_import_selects() {
        const SERVICE: &str = "app/src/orders/sql.repo.ts";
        const CLOCK: Option<&str> = Some("app/src/shared/clock.ts class Clock");
        const ORDER_REPO: Option<&str> = Some("app/src/orders/order.repo.ts interface OrderRepo");
        let cases: &[(&str, &str, &str, bool, Option<&str>)] = &[
            (
                "same file",
                "SqlRepo",
                "",
                false,
                Some("app/src/orders/sql.repo.ts class SqlRepo"),
            ),
            ("not declared or imported", "OrderRepo", "", false, None),
            (
                "imported",
                "OrderRepo",
                "$/app/src/orders/order.repo",
                false,
                ORDER_REPO,
            ),
            (
                "imported with its suffix",
                "OrderRepo",
                "$/app/src/orders/order.repo.ts",
                false,
                ORDER_REPO,
            ),
            (
                "import selects one of two",
                "Formatter",
                "$/app/src/json/formatter",
                false,
                Some("app/src/json/formatter.ts class Formatter"),
            ),
            (
                "declaration file",
                "Options",
                "$/app/src/shared/types",
                false,
                Some("app/src/shared/types.d.ts interface Options"),
            ),
            (
                "stored from the workspace root",
                "OrderRepo",
                "//app/src/orders/order.repo",
                false,
                ORDER_REPO,
            ),
            (
                "written path that reads like one from the workspace root",
                "OrderRepo",
                "app/src/orders/order.repo",
                false,
                None,
            ),
            (
                "path from the repository root",
                "OrderRepo",
                "src/orders/order.repo",
                false,
                ORDER_REPO,
            ),
            (
                "folder from the repository root",
                "Clock",
                "src/shared",
                false,
                CLOCK,
            ),
            (
                "re-exported",
                "Clock",
                "$/app/src/shared/index",
                false,
                CLOCK,
            ),
            (
                "re-exported, two candidates",
                "Formatter",
                "$/app/src/shared/index",
                false,
                None,
            ),
            (
                "default under another name",
                "Timer",
                "$/app/src/shared/clock",
                true,
                CLOCK,
            ),
            (
                "default, two candidates",
                "Clock",
                "$/app/src/orders/sql.repo",
                true,
                None,
            ),
            (
                "name missing from the module",
                "Timer",
                "$/app/src/shared/clock",
                false,
                None,
            ),
            (
                "type alias",
                "OrderId",
                "$/app/src/orders/order.repo",
                false,
                None,
            ),
            (
                "two classes in one file",
                "Twin",
                "$/app/src/shared/twins",
                false,
                None,
            ),
            ("library", "Clock", "typeorm", false, None),
            ("library folder", "Clock", "rxjs/operators", false, None),
            ("scoped path", "Clock", "@app/shared", false, None),
            ("relative path to no file", "Clock", "./gone", false, None),
            (
                "absolute path to no indexed file",
                "Clock",
                "$/app/src/gone",
                false,
                None,
            ),
        ];
        in_both_id_orders(|store| {
            for (case, name, module, default, expected) in cases {
                let found = store.resolve(SERVICE, name, module, *default);
                assert_eq!(found, *expected, "{case}");
            }
            assert_eq!(
                store.resolve(
                    "app/src/csv/formatter.ts",
                    "Formatter",
                    "$/app/src/json/formatter",
                    false
                ),
                Some("app/src/json/formatter.ts class Formatter"),
                "a renamed import beside a local type with the exported name"
            );
        });
    }

    #[test]
    fn a_resolved_type_says_whether_it_is_an_interface_or_abstract() {
        in_both_id_orders(|store| {
            let shape = |file: &str, name: &str| {
                let found = store.index.resolve(file, name, None, false).expect(name);
                (found.is_interface, found.is_abstract)
            };
            assert_eq!(
                shape("app/src/orders/order.repo.ts", "OrderRepo"),
                (true, false)
            );
            assert_eq!(
                shape("app/src/orders/sql.repo.ts", "BaseRepo"),
                (false, true)
            );
            assert_eq!(
                shape("app/src/orders/sql.repo.ts", "SqlRepo"),
                (false, false)
            );
            assert_eq!(
                shape("app/src/orders/audited.repo.ts", "FileRepo"),
                (false, false),
                "a class wins over the interface merged with it"
            );
        });
    }

    #[cfg(unix)]
    #[test]
    fn a_module_path_is_stored_without_its_place_on_disk_and_found_again() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().expect("temp dir");
        let base = dir.path().canonicalize().expect("canonical root");
        for repo in ["ws/app", "ws/app/packages/ui", "ws/apple", "far/linked"] {
            std::fs::create_dir_all(base.join(repo).join(".git")).expect("repo");
        }
        std::fs::write(
            base.join("ws/cairn.json"),
            "{\"include_nested_repos\": true}",
        )
        .expect("config");
        symlink(base.join("far/linked"), base.join("ws/linked")).expect("repo link");
        symlink(base.join("ws"), base.join("shortcut")).expect("workspace link");
        let conn = Connection::open_in_memory().expect("store");
        cairn_store::schema::apply_schema(&conn).expect("schema");
        let layout_of = |workspace: &str| {
            let workspace = base.join(workspace);
            Layout::read(&conn, workspace.to_str().expect("utf8")).expect("layout")
        };
        let cases = [
            ("ws", "ws/app/src/a", Some("//app/src/a")),
            ("shortcut", "ws/app/src/a", Some("//app/src/a")),
            (
                "ws",
                "ws/app/packages/ui/src/a",
                Some("//app/packages/ui/src/a"),
            ),
            ("ws", "ws/apple/src/a", Some("//apple/src/a")),
            ("ws", "far/linked/src/a", Some("//linked/src/a")),
            ("ws", "ws/notes/a", Some("//notes/a")),
            ("ws", "far/other/a", None),
            ("ws/apple", "ws/apple/src/a", Some("//apple/src/a")),
            ("ws/apple", "ws/app/src/a", None),
        ];
        for (workspace, path, stored) in cases {
            let layout = layout_of(workspace);
            let path = base.join(path);
            let module = path.to_str().expect("utf8");
            let found = layout.portable_module(module);
            assert_eq!(found.as_deref(), stored, "{module} in {workspace}");
            if let Some(stored) = stored {
                assert_eq!(layout.locate(stored), Some(path), "{stored} in {workspace}");
                assert_eq!(layout.portable_module(stored), None, "stored once");
            }
        }
        assert_eq!(layout_of("ws").portable_module("./app/a"), None);
        assert_eq!(layout_of("ws").portable_module("app/src/a"), None);
    }

    /// Every stored repository holds a class Repo in src/repo.ts; the class has the repository's id.
    #[cfg(unix)]
    fn index_of_repositories(workspace: &Path, stored: &[&str]) -> TypeIndex {
        let conn = Connection::open_in_memory().expect("store");
        cairn_store::schema::apply_schema(&conn).expect("schema");
        cairn_store::schema::create_type_links(&conn).expect("type links");
        for repo in stored {
            conn.execute(
                "INSERT INTO repos (id, name, path) VALUES (?1, ?1, ?1)",
                [repo],
            )
            .expect("repo");
            conn.execute(
                "INSERT INTO files (id, repo_id, path, language)
                 VALUES (?1, ?1, 'src/repo.ts', 'typescript')",
                [repo],
            )
            .expect("file");
            conn.execute(
                "INSERT INTO symbols (id, file_id, name, kind, line_start)
                 VALUES (?1, ?1, 'Repo', 'class', 1)",
                [repo],
            )
            .expect("class");
        }
        TypeIndex::build(&conn, workspace.to_str().expect("utf8")).expect("index")
    }

    #[cfg(unix)]
    #[test]
    fn a_repository_the_workspace_does_not_hold_shares_no_root_with_another() {
        let dir = tempfile::tempdir().expect("temp dir");
        let base = dir.path().canonicalize().expect("canonical root");
        for repo in ["ws/a", "ws/b", "ws/b/ui"] {
            std::fs::create_dir_all(base.join(repo).join(".git")).expect("repo");
        }
        std::fs::remove_dir(base.join("ws/b/ui/.git")).expect("no longer a repository");
        std::fs::create_dir(base.join("ws/b/libs")).expect("folder");
        std::os::unix::fs::symlink(base.join("ws/a"), base.join("ws/b/libs/a")).expect("link");
        let cases: &[(&str, &str, &[&str], &str)] = &[
            ("all held", "ws", &["a", "b"], "//b/src/repo"),
            ("one of two", "ws/b", &["a", "b"], "//b/src/repo"),
            (
                "under a new name, beside its old rows",
                "ws/b",
                &["a", "old"],
                "//b/src/repo",
            ),
            (
                "nested repositories, none listed now",
                "ws/b",
                &["a", "a/ui", "b", "b/ui"],
                "//b/src/repo",
            ),
            (
                "filed under the empty id",
                "ws/b",
                &["", "/ui", "a"],
                "//src/repo",
            ),
            (
                "scanned id beside the empty one",
                "ws/b",
                &["", "b"],
                "//b/src/repo",
            ),
            (
                "empty id of an unknown repository",
                "ws",
                &["", "/ui", "a", "b"],
                "//b/src/repo",
            ),
            (
                "nested id without its parent",
                "ws/b",
                &["/ui", "b"],
                "//b/src/repo",
            ),
            (
                "folder that is now a link to another repository",
                "ws",
                &["a", "b", "b/libs/a"],
                "//b/src/repo",
            ),
        ];
        for (case, workspace, stored, saved) in cases {
            let index = index_of_repositories(&base.join(workspace), stored);
            for repo in *stored {
                let module = format!("//{}", Path::new(repo).join("src/repo").display());
                let found = index.resolve(repo, "Repo", Some(&module), false);
                assert_eq!(
                    found.map(|found| found.id).as_deref(),
                    Some(*repo),
                    "{case}: {module}"
                );
            }
            let edited = base.join("ws/b/src/repo");
            let module = index.portable_module(edited.to_str().expect("utf8"));
            assert_eq!(module.as_deref(), Some(*saved), "{case}");
        }

        let index = index_of_repositories(&base.join("ws/b"), &["b"]);
        assert!(
            index
                .resolve("b", "Repo", Some("//src/repo"), false)
                .is_none(),
            "a path from outside every repository is not inside the opened one"
        );
    }

    #[test]
    fn a_class_runs_its_own_method_or_the_nearest_inherited_one() {
        const SQL: &str = "app/src/orders/sql.repo.ts class SqlRepo";
        const STRICT: &str = "app/src/rules/rule.ts class StrictRule";
        const STRICT_CHECK: Option<&str> = Some("app/src/rules/rule.ts method StrictRule.check");
        let cases: &[(&str, &str, &str, Option<&str>)] = &[
            ("own", STRICT, "check", STRICT_CHECK),
            (
                "inherited",
                SQL,
                "save",
                Some("app/src/orders/sql.repo.ts method BaseRepo.save"),
            ),
            (
                "static is skipped",
                SQL,
                "close",
                Some("app/src/orders/sql.repo.ts method BaseRepo.close"),
            ),
            (
                "property",
                SQL,
                "find",
                Some("app/src/orders/sql.repo.ts property SqlRepo.find"),
            ),
            (
                "method before property",
                SQL,
                "count",
                Some("app/src/orders/sql.repo.ts method SqlRepo.count"),
            ),
            ("absent", SQL, "drop", None),
            (
                "abstract",
                "app/src/rules/rule.ts class Rule",
                "check",
                None,
            ),
            (
                "abstract again below a body",
                "app/src/rules/rule.ts class LooseRule",
                "check",
                None,
            ),
            ("abstract property", STRICT, "limit", None),
            (
                "parent outside the index",
                "app/src/rules/loop.ts class Outside",
                "save",
                None,
            ),
            (
                "heritage cycle",
                "app/src/rules/loop.ts class Ping",
                "save",
                None,
            ),
            (
                "interface",
                "app/src/orders/order.repo.ts interface OrderRepo",
                "save",
                None,
            ),
        ];
        in_both_id_orders(|store| {
            for (case, class, member, expected) in cases {
                assert_eq!(store.method_run_by(class, member), *expected, "{case}");
            }
        });
    }

    #[test]
    fn a_member_is_abstract_only_when_no_body_is_nearer() {
        let cases = [
            ("app/src/rules/rule.ts class Rule", "check", true),
            ("app/src/rules/rule.ts class StrictRule", "check", false),
            ("app/src/rules/rule.ts class LooseRule", "check", true),
            ("app/src/rules/rule.ts class StrictRule", "limit", true),
            ("app/src/rules/rule.ts class Rule", "absent", false),
        ];
        in_both_id_orders(|store| {
            for (class, member, expected) in cases {
                let found = store.index.is_abstract_on(store.id(class), member);
                assert_eq!(found, expected, "{class} {member}");
            }
        });
    }

    #[test]
    fn descendants_are_the_classes_below_a_type_in_place_order() {
        in_both_id_orders(|store| {
            assert_eq!(
                store.descendants("app/src/orders/order.repo.ts interface OrderRepo"),
                [
                    "app/src/orders/audited.repo.ts class MemoryRepo",
                    "app/src/orders/audited.repo.ts class FileRepo",
                    "app/src/orders/sql.repo.ts class BaseRepo",
                    "app/src/orders/sql.repo.ts class SqlRepo",
                    "lib/src/remote.repo.ts class RemoteRepo",
                ]
            );
            assert_eq!(
                store.descendants("app/src/rules/loop.ts class Ping"),
                ["app/src/rules/loop.ts class Pong"],
                "a cycle ends and leaves the type itself out"
            );
            assert!(
                store
                    .descendants("app/src/orders/sql.repo.ts class SqlRepo")
                    .is_empty()
            );
        });
    }

    /// An index of files, each with one class Found; the id of a file and of its class is its path
    /// with the repository in front.
    fn index_of_files(repos: &[&str], files: &[(&str, String)]) -> (TypeIndex, String) {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().canonicalize().expect("canonical root");
        let conn = Connection::open_in_memory().expect("store");
        cairn_store::schema::apply_schema(&conn).expect("schema");
        cairn_store::schema::create_type_links(&conn).expect("type links");
        for repo in repos {
            std::fs::create_dir_all(root.join(repo).join(".git")).expect("repo dir");
            conn.execute(
                "INSERT INTO repos (id, name, path) VALUES (?1, ?1, ?1)",
                [repo],
            )
            .expect("repo");
        }
        for (repo, path) in files {
            conn.execute(
                "INSERT INTO files (id, repo_id, path, language)
                 VALUES (?1 || ' ' || ?2, ?1, ?2, 'typescript')",
                [*repo, path],
            )
            .expect("file");
            conn.execute(
                "INSERT INTO symbols (id, file_id, name, kind, line_start)
                 VALUES (?1 || ' ' || ?2, ?1 || ' ' || ?2, 'Found', 'class', 1)",
                [*repo, path],
            )
            .expect("class");
        }
        let index = TypeIndex::build(&conn, root.to_str().expect("utf8")).expect("index");
        (index, root.to_string_lossy().into_owned())
    }

    #[test]
    fn a_windows_path_has_the_same_names_whichever_separator_is_written() {
        const REPO: &str = r"\\?\C:\ws\app\src\orders\order.repo.ts";
        const MAIN: &str = r"\\?\C:\ws\app\src\main.ts";
        let mut paths: PathTree<&str> = PathTree::default();
        paths.insert(names_in(REPO, true).map(Cow::from), REPO);
        let main = paths.insert(names_in(MAIN, true).map(Cow::from), MAIN);
        let src = paths.parents[main];
        let app = paths.parents[src];
        let found = |folder: usize, module: &str| {
            let names: Vec<&str> = names_in(module, true).collect();
            paths.first_file(folder, &paths.ways_to(&names)).copied()
        };
        let top = PathTree::<&str>::TOP;

        let canonical = r"\\?\C:\ws\app\src\orders\order.repo";
        assert_eq!(found(top, canonical), Some(REPO));
        let below_canonical_folder = r"\\?\C:\ws\app\src/orders/order.repo";
        assert_eq!(found(top, below_canonical_folder), Some(REPO));
        assert_eq!(found(app, "src/orders/order.repo"), Some(REPO));
        assert_eq!(found(src, "src/orders/order.repo"), None);
        let folder_without_index = r"\\?\C:\ws\app\src\";
        assert_eq!(found(top, folder_without_index), None);

        let on_unix: Vec<&str> = names_in(r"src/a\b.ts", false).collect();
        assert_eq!(on_unix, ["src", r"a\b.ts"]);
    }

    #[test]
    fn a_module_is_searched_once_and_without_a_look_at_every_path_above_the_file() {
        const DEPTH: usize = 300;
        const CALLS: usize = 200;
        let time_in_folder = |depth: usize, one_module: bool| {
            let deep = "d/".repeat(depth);
            let files: Vec<(&str, String)> = std::iter::once(("app", format!("{deep}service.ts")))
                .chain(
                    (0..=depth).map(|above| ("app", format!("{}x/other.ts", "d/".repeat(above)))),
                )
                .collect();
            let (index, _) = index_of_files(&["app"], &files);
            let importer = format!("app {deep}service.ts");
            let modules: Vec<String> = (0..CALLS)
                .map(|n| format!("x/repo{}", if one_module { 0 } else { n }))
                .collect();
            (0..3)
                .map(|_| {
                    let started = std::time::Instant::now();
                    for module in &modules {
                        assert!(
                            index
                                .resolve(&importer, "Found", Some(module), false)
                                .is_none()
                        );
                    }
                    started.elapsed()
                })
                .min()
                .expect("a time")
        };
        let mut slow = Vec::new();
        for (case, one_module) in [("one module", true), ("a module for each call", false)] {
            let (deep, flat) = (
                time_in_folder(DEPTH, one_module),
                time_in_folder(1, one_module),
            );
            if deep > flat * 40 {
                slow.push(format!("{case}: {deep:?}, {flat:?} in a flat folder"));
            }
        }
        assert!(slow.is_empty(), "{slow:#?}");
    }

    #[test]
    fn a_module_leads_to_the_file_that_a_search_by_path_text_finds() {
        const NAMES: [&str; 5] = ["a", "b", "index", "x.ts", "a.d"];
        const ENDS: [&str; 9] = [
            "",
            ".ts",
            ".tsx",
            ".d.ts",
            ".js",
            ".jsx",
            "/index.ts",
            "/index.js",
            ".mts",
        ];
        const REPOS: [&str; 3] = ["app", "app/a", "lib"];
        let mut random = numbers();
        let mut found_any = 0;
        for round in 0..150 {
            let some_path = |random: &mut dyn FnMut(usize) -> usize, longest: usize| -> String {
                let names: Vec<&str> = (0..1 + random(longest)).map(|_| NAMES[random(5)]).collect();
                names.join("/")
            };
            let files: BTreeSet<(&str, String)> = (0..25)
                .map(|_| {
                    let path = some_path(&mut random, 5);
                    (REPOS[random(3)], format!("{path}{}", ENDS[random(9)]))
                })
                .collect();
            let files: Vec<(&str, String)> = files.into_iter().collect();
            let (index, root) = index_of_files(&REPOS, &files);
            let mut by_text: HashMap<String, String> = HashMap::new();
            for (repo, path) in &files {
                by_text
                    .entry(format!("{root}/{repo}/{path}"))
                    .or_insert(format!("{repo} {path}"));
            }
            for _ in 0..60 {
                let (repo, importer) = &files[random(files.len())];
                let path = some_path(&mut random, 3);
                let module = match random(12) {
                    0 => format!("//{}/{path}", REPOS[random(3)]),
                    1 => format!("{root}/{}/{path}", REPOS[random(3)]),
                    2 => format!("{path}/"),
                    3 => path.replacen('/', "//", 1),
                    4 => path.replacen('/', "/./", 1),
                    5 => format!("{path}/../{}", NAMES[random(5)]),
                    6 => path,
                    _ => format!("{path}/{}", NAMES[random(5)]),
                };
                let starts: Vec<String> = if let Some(place) = module.strip_prefix("//") {
                    // The place of a repository itself is a folder, not the start of a file name.
                    let end = if REPOS.contains(&place) { "/" } else { "" };
                    vec![format!("{root}/{place}{end}")]
                } else if module.starts_with(&root) {
                    vec![module.clone()]
                } else if module.contains('/') {
                    let top = format!("{root}/{repo}");
                    let file = format!("{top}/{importer}");
                    file.match_indices('/')
                        .map(|(slash, _)| &file[..slash])
                        .filter(|folder| folder.len() >= top.len())
                        .map(|folder| format!("{folder}/{module}"))
                        .rev()
                        .collect()
                } else {
                    Vec::new()
                };
                let expected = starts.iter().find_map(|start| {
                    let index = format!(
                        "{start}{}index",
                        if start.ends_with('/') { "" } else { "/" }
                    );
                    [start, &index]
                        .into_iter()
                        .flat_map(|base| MODULE_SUFFIXES.iter().map(move |s| format!("{base}{s}")))
                        .find_map(|path| by_text.get(&path))
                });
                let importer = format!("{repo} {importer}");
                let found = index.resolve(&importer, "Found", Some(&module), false);
                assert_eq!(
                    found.as_ref().map(|found| &found.id),
                    expected,
                    "round {round}: {module} from {importer} among {files:?}"
                );
                found_any += usize::from(expected.is_some());
            }
        }
        assert!(found_any > 500, "{found_any}");
    }

    /// The same pseudo-random numbers in every run, each below the given one.
    fn numbers() -> impl FnMut(usize) -> usize {
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        move |below| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 33) as usize % below
        }
    }

    /// Types with random parents, cycles included, that declare "run" in random ways.
    fn random_types(random: &mut impl FnMut(usize) -> usize) -> TypeIndex {
        let mut index = TypeIndex::default();
        for is_test in [false, true, false] {
            index.files.push(SourceFile {
                folder: (0, 0),
                is_test,
                types: Vec::new(),
                types_by_name: HashMap::new(),
                other_names: HashSet::new(),
            });
        }
        let count = 2 + random(9);
        for position in 0..count {
            let id = format!("type {position}");
            index.type_by_id.insert(id.clone(), position);
            index.types.push(TypeDecl {
                declared: TypeRef {
                    id,
                    is_interface: random(4) == 0,
                    is_abstract: false,
                },
                file: random(3),
                superclass: None,
                children: Vec::new(),
                place: 0,
            });
        }
        for child in 0..count {
            for _ in 0..random(3) {
                let parent = random(count);
                index.types[parent].children.push(child);
                let is_class = |position: usize| !index.types[position].declared.is_interface;
                if is_class(child) && is_class(parent) && index.types[child].superclass.is_none() {
                    index.types[child].superclass = Some(parent);
                }
            }
        }
        for row in 0..random(count * 2) {
            let member = match random(4) {
                0 => Member::Abstract,
                1 => Member::Property(format!("property {row}")),
                _ => Member::Method(format!("method {row}")),
            };
            let named = index.members.entry("run".to_string()).or_default();
            named.declared.push(Declared {
                owner: random(count),
                is_under_type_id: random(5) > 0,
                member,
            });
        }
        index.order_members();
        index
    }

    /// The declaration found by climbing the parents of a class.
    fn climb(index: &TypeIndex, class: usize) -> Option<&Declared> {
        let declared = &index.members.get("run")?.declared;
        let parents = std::iter::successors(Some(class), |&class| index.types[class].superclass);
        parents
            .take(index.types.len())
            .find_map(|class| declared.iter().find(|d| d.owner == class))
    }

    /// The implementations found by asking every class below the type.
    fn ask_every_class(index: &TypeIndex, root: usize) -> Vec<Implementation<'_>> {
        let mut below = Implementations::new(index).classes_below(root);
        below.sort_unstable();
        let own = climb(index, root).filter(|d| d.owner == root && d.is_under_type_id);
        let mut found: Vec<(&str, usize)> = own
            .and_then(|own| Some((own.member.body()?, root)))
            .into_iter()
            .collect();
        for &class in &below {
            let Some((declared, method)) =
                climb(index, class).and_then(|d| Some((d, d.member.body()?)))
            else {
                continue;
            };
            if let Some((_, named)) = found.iter_mut().find(|(known, _)| *known == method) {
                if index.is_in_test(*named) && !index.is_in_test(class) {
                    *named = class;
                }
                continue;
            }
            let is_known = declared.is_under_type_id
                && (declared.owner == root || below.contains(&declared.owner));
            found.push((method, if is_known { declared.owner } else { class }));
        }
        let class_id = |class: usize| index.types[class].declared.id.as_str();
        found
            .into_iter()
            .map(|(method_id, class)| Implementation {
                method_id,
                class_id: class_id(class),
            })
            .collect()
    }

    #[test]
    fn lookups_by_place_answer_as_a_climb_through_every_class_does() {
        let mut random = numbers();
        for round in 0..4_000 {
            let index = random_types(&mut random);
            let mut implementations = Implementations::new(&index);
            for class in 0..index.types.len() {
                let id = &index.types[class].declared.id;
                let expected = climb(&index, class).and_then(|found| found.member.body());
                assert_eq!(
                    index.method_run_by(id, "run").as_deref(),
                    expected,
                    "{round} {id}"
                );
                assert_eq!(
                    implementations.of(id, "run"),
                    ask_every_class(&index, class),
                    "{round} {id}"
                );
            }
        }
    }

    #[test]
    fn types_in_one_large_file_are_found_as_fast_as_in_many_small_ones() {
        const TYPES: usize = 10_000;
        let build_time = |files: usize| {
            let dir = tempfile::tempdir().expect("temp dir");
            std::fs::create_dir(dir.path().join("app")).expect("repo dir");
            let conn = Connection::open_in_memory().expect("store");
            cairn_store::schema::apply_schema(&conn).expect("schema");
            cairn_store::schema::create_type_links(&conn).expect("type links");
            conn.execute_batch(&format!(
                "INSERT INTO repos (id, name, path) VALUES ('app', 'app', 'app');
                 CREATE TEMP TABLE n AS WITH RECURSIVE n(i) AS
                     (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i + 1 < {TYPES}) SELECT i FROM n;
                 INSERT INTO files (id, repo_id, path, language)
                     SELECT 'f' || i, 'app', i || '.ts', 'typescript' FROM n WHERE i < {files};
                 INSERT INTO symbols (id, file_id, name, kind, line_start)
                     SELECT 's' || i, 'f' || (i % {files}), 'Type' || i, 'class', i FROM n;
                 INSERT INTO type_facts
                     SELECT 'extends', 's' || i, NULL, i, 0, NULL, 'Type' || i, NULL, 0, 0 FROM n;"
            ))
            .expect("rows");
            (0..3)
                .map(|_| {
                    let started = std::time::Instant::now();
                    TypeIndex::build(&conn, &dir.path().to_string_lossy()).expect("index");
                    started.elapsed()
                })
                .min()
                .expect("a time")
        };
        let (one_file, many_files) = (build_time(1), build_time(TYPES));
        assert!(
            one_file < many_files * 4,
            "{one_file:?} for one file, {many_files:?} for {TYPES} files"
        );
    }
}
