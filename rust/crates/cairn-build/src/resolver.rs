//! Import-aware edge resolver: exact/ambiguous/unresolved triage over the `.kg` tables.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use rusqlite::Connection;
use serde_json::json;

use crate::type_index::{TypeIndex, WEB_FILE, is_windows_path};

/// Languages whose `calls` edges resolve through `resolve_generic_edge`.
const GENERIC_TIER_LANGUAGES: &[&str] = &["rust"];

/// Symbol kinds that are members of a type (never types themselves).
const MEMBER_KINDS: &[&str] = &[
    "method", "function", "property", "variable", "field", "constant",
];

const REPAIR_SQL: &str = "UPDATE edges SET target_id = ?, target_name = ?, resolution = ?, \
     resolution_basis = ? WHERE id = ?";

const RESOLVE_SQL: &str = "UPDATE edges SET target_id = ?, target_name = ?, resolution = ?, \
     resolution_basis = ?, ref_name = ?, receiver_type = ?, call_arity = ? WHERE id = ?";

const REPOS_IMPORTING: &str = "SELECT DISTINCT f.repo_id FROM edges e INDEXED BY idx_edges_target
     JOIN symbols s ON s.id = e.source_id
     JOIN files f ON f.id = s.file_id
     WHERE e.kind = 'imports'
       AND e.target_id IN (SELECT id FROM symbols WHERE file_id = ?)";

/// Resolution label stored in `edges.resolution`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Label {
    Exact,
    Ambiguous,
    Unresolved,
}

impl Label {
    /// The label string written to the store.
    pub fn as_str(self) -> &'static str {
        match self {
            Label::Exact => "exact",
            Label::Ambiguous => "ambiguous",
            Label::Unresolved => "unresolved",
        }
    }
}

/// Tier that pinned an `exact` edge, stored in `edges.resolution_basis`.
/// `SameRepo` and `Global` rest on name uniqueness alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Basis {
    Receiver,
    SameFile,
    Import,
    SameRepo,
    Global,
}

impl Basis {
    /// The basis string written to the store.
    pub fn as_str(self) -> &'static str {
        match self {
            Basis::Receiver => "receiver",
            Basis::SameFile => "same_file",
            Basis::Import => "import",
            Basis::SameRepo => "same_repo",
            Basis::Global => "global",
        }
    }
}

/// A resolved edge target: its id, label, and the tier behind an `exact` label.
pub type Verdict = (Option<String>, Label, Option<Basis>);

fn exact(id: String, basis: Basis) -> Verdict {
    (Some(id), Label::Exact, Some(basis))
}

const AMBIGUOUS: Verdict = (None, Label::Ambiguous, None);
const UNRESOLVED: Verdict = (None, Label::Unresolved, None);

/// Per-label resolution counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    pub exact: usize,
    pub ambiguous: usize,
    pub unresolved: usize,
}

impl Stats {
    /// Increment the counter for `label`.
    pub fn record(&mut self, label: Label) {
        match label {
            Label::Exact => self.exact += 1,
            Label::Ambiguous => self.ambiguous += 1,
            Label::Unresolved => self.unresolved += 1,
        }
    }
}

/// Symbol kinds whose body is a private scope for the symbols declared in it.
const CALLABLE_KINDS: &[&str] = &["function", "method", "constructor"];

/// One bare-name candidate for an edge target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cand {
    pub id: String,
    pub repo: String,
    pub file_id: String,
    pub qname: Option<String>,
    pub arity: Option<i64>,
    /// Declared directly inside a callable, so no other file can name it.
    pub local: bool,
    /// A method: reached through a receiver, never by its bare name.
    pub method: bool,
}

/// Edge-resolution inputs: global symbol index plus repo-scoped side indexes.
#[derive(Debug, Clone, Default)]
pub struct ResolverIndexes {
    pub symbols_by_name: HashMap<String, Vec<Cand>>,
    pub imports_by_file: HashMap<String, Vec<String>>,
    pub aliases_by_file: HashMap<String, HashMap<String, String>>,
    pub members_by_type: HashMap<(String, String), Vec<String>>,
    pub ancestors: HashMap<String, Vec<String>>,
    /// file id -> (repo, repo-relative path).
    pub files: HashMap<String, (String, String)>,
}

/// One edge awaiting resolution (the builder's in-memory signal slots).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdgeSignal {
    pub edge_id: String,
    pub target_name: String,
    pub receiver_type: Option<String>,
    pub call_arity: Option<i64>,
    pub generic_tier: bool,
}

impl ResolverIndexes {
    /// Build all indexes; `repo_id` scopes imports/members/ancestors, symbols stay global.
    pub fn build(conn: &Connection, repo_id: Option<&str>) -> rusqlite::Result<Self> {
        let symbols_by_name = build_symbol_index(conn)?;
        let (imports_by_file, aliases_by_file) = build_import_index(conn, repo_id)?;
        let members_by_type = build_members_index(conn, repo_id)?;
        let ancestors = build_ancestor_index(conn, repo_id)?;
        Ok(Self {
            symbols_by_name,
            imports_by_file,
            aliases_by_file,
            members_by_type,
            ancestors,
            files: build_file_index(conn)?,
        })
    }

    /// Symbols, files and imports of every repository; `scope_to` adds the type indexes.
    fn unscoped(conn: &Connection) -> rusqlite::Result<Self> {
        let (imports_by_file, aliases_by_file) = build_import_index(conn, None)?;
        Ok(Self {
            symbols_by_name: build_symbol_index(conn)?,
            imports_by_file,
            aliases_by_file,
            files: build_file_index(conn)?,
            ..Self::default()
        })
    }

    fn scope_to(&mut self, conn: &Connection, repo: &str) -> rusqlite::Result<()> {
        self.members_by_type = build_members_index(conn, Some(repo))?;
        self.ancestors = build_ancestor_index(conn, Some(repo))?;
        Ok(())
    }
}

/// Ids of the symbols declared directly inside a callable.
fn callable_local_ids(conn: &Connection) -> rusqlite::Result<HashSet<String>> {
    let kinds = CALLABLE_KINDS
        .iter()
        .map(|kind| format!("'{kind}'"))
        .collect::<Vec<_>>()
        .join(",");
    let mut stmt = conn.prepare(&format!(
        "SELECT c.target_id FROM edges c JOIN symbols p ON p.id = c.source_id
         WHERE c.kind = 'contains' AND c.target_id IS NOT NULL AND p.kind IN ({kinds})"
    ))?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    rows.collect()
}

fn build_file_index(conn: &Connection) -> rusqlite::Result<HashMap<String, (String, String)>> {
    let mut stmt = conn.prepare("SELECT id, repo_id, path FROM files")?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?;
    rows.collect()
}

/// Build a global bare-name -> candidates index over non-module symbols.
fn build_symbol_index(conn: &Connection) -> rusqlite::Result<HashMap<String, Vec<Cand>>> {
    let locals = callable_local_ids(conn)?;
    let mut index: HashMap<String, Vec<Cand>> = HashMap::new();
    let mut stmt = conn.prepare(
        "SELECT s.id AS sid, s.name AS name, s.qualified_name AS qname,
                f.repo_id AS repo, f.id AS file_id, s.arity AS arity,
                s.kind = 'method' AS method
         FROM symbols s JOIN files f ON s.file_id = f.id
         WHERE s.kind != 'module'",
    )?;
    let rows = stmt.query_map([], |r| {
        let id: String = r.get("sid")?;
        Ok((
            r.get::<_, String>("name")?,
            Cand {
                local: locals.contains(&id),
                id,
                repo: r.get("repo")?,
                file_id: r.get("file_id")?,
                qname: r.get("qname")?,
                arity: r.get("arity")?,
                method: r.get("method")?,
            },
        ))
    })?;
    for row in rows {
        let (name, cand) = row?;
        index.entry(name).or_default().push(cand);
    }
    Ok(index)
}

type ImportIndex = (
    HashMap<String, Vec<String>>,
    HashMap<String, HashMap<String, String>>,
);

/// Build per-file import and alias indexes over the `imports` table.
fn build_import_index(conn: &Connection, repo_id: Option<&str>) -> rusqlite::Result<ImportIndex> {
    fn row(r: &rusqlite::Row) -> rusqlite::Result<(String, String, Option<String>)> {
        Ok((
            r.get("file_id")?,
            r.get("imported_path")?,
            r.get("local_alias")?,
        ))
    }
    let mut rows: Vec<(String, String, Option<String>)> = match repo_id {
        Some(repo) => {
            let mut stmt = conn.prepare(
                "SELECT i.file_id AS file_id, i.imported_path AS imported_path,
                        i.local_alias AS local_alias
                 FROM imports i JOIN files f ON i.file_id = f.id
                 WHERE f.repo_id = ?",
            )?;
            stmt.query_map([repo], row)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        }
        None => {
            let mut stmt =
                conn.prepare("SELECT file_id, imported_path, local_alias FROM imports")?;
            stmt.query_map([], row)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        }
    };
    if rows.iter().any(|(_, path, _)| is_windows_path(path)) {
        let web_files: HashSet<String> = conn
            .prepare(&format!("SELECT f.id FROM files f WHERE {WEB_FILE}"))?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for (file_id, path, _) in &mut rows {
            if is_windows_path(path) && web_files.contains(file_id) {
                *path = path.replace('\\', "/");
            }
        }
    }
    let mut imports: HashMap<String, Vec<String>> = HashMap::new();
    let mut aliases: HashMap<String, HashMap<String, String>> = HashMap::new();
    for (file_id, path, alias) in rows.drain(..) {
        imports
            .entry(file_id.clone())
            .or_default()
            .push(path.clone());
        if let Some(alias) = alias {
            aliases.entry(file_id).or_default().insert(alias, path);
        }
    }
    Ok((imports, aliases))
}

fn member_kind_params<'a>(repo_slot: Option<&'a [&'a str; 1]>) -> Vec<&'a dyn rusqlite::ToSql> {
    let mut params: Vec<&dyn rusqlite::ToSql> = MEMBER_KINDS
        .iter()
        .map(|k| k as &dyn rusqlite::ToSql)
        .collect();
    if let Some(slot) = repo_slot {
        params.push(&slot[0]);
    }
    params
}

/// Build a {(enclosing_type_simple_name, member_name): [symbol_id, ...]} index.
fn build_members_index(
    conn: &Connection,
    repo_id: Option<&str>,
) -> rusqlite::Result<HashMap<(String, String), Vec<String>>> {
    let repo_join = if repo_id.is_some() {
        " JOIN files f ON s.file_id = f.id"
    } else {
        ""
    };
    let repo_where = if repo_id.is_some() {
        " AND f.repo_id = ?"
    } else {
        ""
    };
    let member_ph = MEMBER_KINDS
        .iter()
        .map(|_| "?")
        .collect::<Vec<_>>()
        .join(",");
    let repo_slot: Option<[&str; 1]> = repo_id.map(|r| [r]);
    let params = member_kind_params(repo_slot.as_ref());

    let type_sql = format!(
        "SELECT DISTINCT s.name AS name FROM symbols s{repo_join} \
         WHERE s.kind NOT IN ({member_ph}) AND s.kind != 'module'{repo_where}"
    );
    let mut type_names: HashSet<String> = HashSet::new();
    let mut stmt = conn.prepare(&type_sql)?;
    let mapped = stmt.query_map(params.as_slice(), |r| r.get::<_, String>(0))?;
    for row in mapped {
        type_names.insert(row?);
    }

    let member_sql = format!(
        "SELECT s.id AS sid, s.name AS member, s.qualified_name AS qname \
         FROM symbols s{repo_join} WHERE s.kind IN ({member_ph}){repo_where}"
    );
    let mut idx: HashMap<(String, String), Vec<String>> = HashMap::new();
    let mut stmt = conn.prepare(&member_sql)?;
    let mapped = stmt.query_map(params.as_slice(), |r| {
        Ok((
            r.get::<_, String>("sid")?,
            r.get::<_, String>("member")?,
            r.get::<_, Option<String>>("qname")?,
        ))
    })?;
    for row in mapped {
        let (sid, member, qname) = row?;
        let q = qname.unwrap_or_default().replace('/', ".");
        let segs: Vec<&str> = if q.is_empty() {
            Vec::new()
        } else {
            q.split('.').collect()
        };
        if segs.len() >= 2 && type_names.contains(segs[segs.len() - 2]) {
            let key = (segs[segs.len() - 2].to_string(), member);
            idx.entry(key).or_default().push(sid);
        }
    }
    Ok(idx)
}

/// Build a {child_type_name: [parent_type_name, ...]} index from inheritance edges.
/// Types that share a name share one parent list, so its order must not depend on
/// when a file was stored: by edge kind, then in scan order, then as written.
fn build_ancestor_index(
    conn: &Connection,
    repo_id: Option<&str>,
) -> rusqlite::Result<HashMap<String, Vec<String>>> {
    let mut stmt = conn.prepare(
        "SELECT src.name AS child, COALESCE(e.ref_name, e.target_name) AS parent,
                e.kind AS kind, f.repo_id AS repo, f.path AS path
         FROM edges e JOIN symbols src ON e.source_id = src.id
         JOIN files f ON src.file_id = f.id
         WHERE (?1 IS NULL OR f.repo_id = ?1)
           AND e.kind IN ('extends', 'implements', 'embeds')
           AND src.name != '' AND COALESCE(e.ref_name, e.target_name) != ''
         ORDER BY e.rowid",
    )?;
    let mut rows = stmt
        .query_map([repo_id], |r| {
            Ok(HeritageRow {
                child: r.get("child")?,
                parent: r.get("parent")?,
                kind: r.get("kind")?,
                repo: r.get("repo")?,
                path: r.get("path")?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    rows.sort_by(|a, b| {
        (&a.kind, &a.repo)
            .cmp(&(&b.kind, &b.repo))
            .then_with(|| scan_order(&a.path).cmp(scan_order(&b.path)))
    });

    let mut ancestors: HashMap<String, Vec<String>> = HashMap::new();
    for row in rows {
        ancestors.entry(row.child).or_default().push(row.parent);
    }
    Ok(ancestors)
}

struct HeritageRow {
    child: String,
    parent: String,
    kind: String,
    repo: String,
    path: String,
}

/// Sort key of a repo-relative path in the scanner's walk: a folder's own files
/// come before its subfolders.
fn scan_order(path: &str) -> impl Iterator<Item = (bool, &str)> {
    let mut parts = path.split('/').peekable();
    std::iter::from_fn(move || {
        let part = parts.next()?;
        Some((parts.peek().is_some(), part))
    })
}

/// Symbol ids for `member` on `recv_type`, walking ancestors until found.
fn members_of(recv_type: &str, member: &str, ix: &ResolverIndexes) -> Vec<String> {
    fn walk(
        recv_type: &str,
        member: &str,
        ix: &ResolverIndexes,
        seen: &mut HashSet<String>,
    ) -> Vec<String> {
        if !seen.insert(recv_type.to_string()) {
            return Vec::new();
        }
        if let Some(hits) = ix
            .members_by_type
            .get(&(recv_type.to_string(), member.to_string()))
            && !hits.is_empty()
        {
            return hits.clone();
        }
        if let Some(parents) = ix.ancestors.get(recv_type) {
            for parent in parents {
                let hits = walk(parent, member, ix, seen);
                if !hits.is_empty() {
                    return hits;
                }
            }
        }
        Vec::new()
    }
    let mut seen = HashSet::new();
    walk(recv_type, member, ix, &mut seen)
}

/// The id `call_arity` uniquely picks from `cands`, else `None`.
fn arity_unique_match(cands: &[&Cand], call_arity: Option<i64>) -> Option<String> {
    let call_arity = call_arity?;
    let mut matches = cands.iter().filter(|c| c.arity == Some(call_arity));
    let first = matches.next()?;
    if matches.next().is_none() {
        Some(first.id.clone())
    } else {
        None
    }
}

/// Count matching trailing segments of `a` and `b` (longest run).
fn common_suffix_len(a: &[&str], b: &[&str]) -> usize {
    let n = a.len().min(b.len());
    let mut run = 0;
    for j in 1..=n {
        if a[a.len() - j] == b[b.len() - j] {
            run = j;
        } else {
            break;
        }
    }
    run
}

/// Narrow `cands` to those made reachable by one of the file's imports,
/// keeping only the highest-scoring (most specific) tier.
fn import_aware_candidates<'a>(
    target_name: &str,
    my_imports: &[String],
    cands: &'a [Cand],
) -> Vec<&'a Cand> {
    let import_paths: Vec<String> = my_imports.iter().map(|imp| imp.replace('/', ".")).collect();
    let import_tails: Vec<Vec<&str>> = import_paths
        .iter()
        .map(|imp| imp.split('.').collect())
        .collect();
    if import_tails.is_empty() {
        return Vec::new();
    }

    let mut best: Vec<(usize, &'a Cand)> = Vec::new();
    for cand in cands {
        let qname = cand.qname.as_deref().unwrap_or("").replace('/', ".");
        let mut qsegs: Vec<&str> = if qname.is_empty() {
            vec![target_name]
        } else {
            qname.split('.').collect()
        };
        if qsegs.is_empty() || (qsegs.len() == 1 && qsegs[0].is_empty()) {
            qsegs = vec![target_name];
        }
        let mut longest = 0usize;
        for tail in &import_tails {
            let suffix_len = common_suffix_len(&qsegs, tail);
            let mut prefix_len = 0usize;
            if !qsegs.is_empty() {
                if qsegs.windows(tail.len()).any(|w| w == tail.as_slice()) {
                    prefix_len = tail.len();
                }
                if prefix_len == 0 && tail[tail.len() - 1] == qsegs[0] {
                    prefix_len = 1;
                }
            }
            longest = longest.max(suffix_len.max(prefix_len));
        }
        if longest >= 1 {
            best.push((longest, cand));
        }
    }

    if best.is_empty() {
        return Vec::new();
    }
    let max_len = best.iter().map(|(score, _)| *score).max().unwrap_or(0);
    best.into_iter()
        .filter(|(score, _)| *score == max_len)
        .map(|(_, cand)| cand)
        .collect()
}

/// The one candidate that is a member named `target` of `recv` or an ancestor;
/// several typed members bind only a unique one in the caller's own file.
fn receiver_match(
    cands: &[Cand],
    recv: &str,
    target: &str,
    source_file_id: &str,
    ix: &ResolverIndexes,
) -> Option<String> {
    let members: HashSet<String> = members_of(recv, target, ix).into_iter().collect();
    let typed: Vec<&Cand> = cands.iter().filter(|c| members.contains(&c.id)).collect();
    if let [only] = typed.as_slice() {
        return Some(only.id.clone());
    }
    let mut same_file = typed.iter().filter(|c| c.file_id == source_file_id);
    let first = same_file.next()?;
    same_file.next().is_none().then(|| first.id.clone())
}

/// The crate directory and module path a Rust source file defines:
/// `a/b/src/x/y.rs` is module `x::y` of the crate at `a/b`.
fn crate_module(path: &str) -> Option<(&str, Vec<&str>)> {
    let (crate_dir, in_src) = match path.rsplit_once("/src/") {
        Some(split) => split,
        None => ("", path.strip_prefix("src/")?),
    };
    let mut module: Vec<&str> = in_src.strip_suffix(".rs")?.split('/').collect();
    if module.last() == Some(&"mod") || matches!(module.as_slice(), ["lib"] | ["main"]) {
        module.pop();
    }
    (module.first() != Some(&"bin")).then_some((crate_dir, module))
}

/// The one free function among `named` that the module path `module` (its
/// crate root first) holds, as seen from `source_file_id`.
fn module_function(
    named: &[Cand],
    module: &[&str],
    source_file_id: &str,
    ix: &ResolverIndexes,
    call_arity: Option<i64>,
) -> Option<String> {
    let (root, submodules) = module.split_first()?;
    let (source_repo, source_path) = ix.files.get(source_file_id)?;
    let source_crate = crate_module(source_path).map(|(dir, _)| dir);
    let in_named_crate = |repo: &str, dir: &str| match *root {
        "self" | "super" => false,
        "crate" => repo == source_repo && Some(dir) == source_crate,
        name => {
            dir.rsplit('/')
                .next()
                .map(|d| d.replace('-', "_"))
                .as_deref()
                == Some(name)
        }
    };
    let held: Vec<&Cand> = named
        .iter()
        .filter(|c| !c.method && !c.local && !nested_in_file(c))
        .filter(|c| {
            ix.files
                .get(&c.file_id)
                .and_then(|(repo, path)| Some((repo, crate_module(path)?)))
                .is_some_and(|(repo, (dir, held_in))| {
                    held_in == submodules && in_named_crate(repo, dir)
                })
        })
        .collect();
    let in_source_repo: Vec<&Cand> = held
        .iter()
        .copied()
        .filter(|c| c.repo == *source_repo)
        .collect();
    let held = if in_source_repo.is_empty() {
        held
    } else {
        in_source_repo
    };
    match held.as_slice() {
        [only] => Some(only.id.clone()),
        several => arity_unique_match(several, call_arity),
    }
}

/// Declared inside an inline module or type, so its file's module path alone does not name it.
fn nested_in_file(c: &Cand) -> bool {
    c.qname.as_deref().is_some_and(|q| q.contains('.'))
}

/// The path `use` binds `name` to in `file_id`, by alias or by last segment.
fn imported_path<'a>(name: &str, file_id: &str, ix: &'a ResolverIndexes) -> Option<&'a str> {
    if let Some(path) = ix.aliases_by_file.get(file_id).and_then(|a| a.get(name)) {
        return Some(path);
    }
    ix.imports_by_file
        .get(file_id)?
        .iter()
        .map(String::as_str)
        .find(|path| path.rsplit("::").next() == Some(name))
}

/// Resolve a call from a tier with no type inference: a typed receiver, the
/// caller's own file, or a module path spelled by the call or a `use` pins
/// the target; a bare name alone never does.
pub fn resolve_generic_edge(
    target_name: &str,
    source_file_id: &str,
    ix: &ResolverIndexes,
    receiver_type: Option<&str>,
    call_arity: Option<i64>,
) -> Verdict {
    let no_cands: Vec<Cand> = Vec::new();
    let named = |name: &str| ix.symbols_by_name.get(name).unwrap_or(&no_cands);
    let in_module = |path: &str, function: &str| {
        let module: Vec<&str> = path.split("::").collect();
        module_function(named(function), &module, source_file_id, ix, call_arity)
            .map_or(UNRESOLVED, |id| exact(id, Basis::Import))
    };
    if let Some(recv) = receiver_type.filter(|r| !r.is_empty()) {
        if !cairn_parse::generic::is_module_path(recv) {
            return receiver_match(named(target_name), recv, target_name, source_file_id, ix)
                .map_or(UNRESOLVED, |id| exact(id, Basis::Receiver));
        }
        let (head, rest) = recv.split_once("::").unwrap_or((recv, ""));
        return match imported_path(head, source_file_id, ix) {
            Some(imported) if rest.is_empty() => in_module(imported, target_name),
            Some(imported) => in_module(&format!("{imported}::{rest}"), target_name),
            None => in_module(recv, target_name),
        };
    }
    let same_file: Vec<&Cand> = named(target_name)
        .iter()
        .filter(|c| c.file_id == source_file_id && !c.method)
        .collect();
    let pinned = match same_file.as_slice() {
        [only] => Some(only.id.clone()),
        several => arity_unique_match(several, call_arity),
    };
    if let Some(id) = pinned {
        return exact(id, Basis::SameFile);
    }
    match imported_path(target_name, source_file_id, ix).and_then(|p| p.rsplit_once("::")) {
        Some((module, function)) => in_module(module, function),
        None => UNRESOLVED,
    }
}

/// Resolve one edge target: its id, label, and the deciding tier when exact.
pub fn resolve_edge(
    target_name: &str,
    source_file_id: &str,
    source_repo: &str,
    ix: &ResolverIndexes,
    receiver_type: Option<&str>,
    call_arity: Option<i64>,
) -> Verdict {
    let mut target = target_name.to_string();

    // Rewrite explicit local aliases before the tier walk.
    if let Some(imported) = ix
        .aliases_by_file
        .get(source_file_id)
        .and_then(|aliases| aliases.get(&target))
    {
        let dotted = imported.replace('/', ".");
        let segs: Vec<&str> = dotted.split('.').collect();
        if let Some(&last) = segs.last()
            && !last.is_empty()
        {
            target = last.to_string();
        }
    }

    let no_cands: Vec<Cand> = Vec::new();
    let named = ix.symbols_by_name.get(&target).unwrap_or(&no_cands);
    let nameable = |c: &&Cand| !c.local || c.file_id == source_file_id;
    let visible: Vec<Cand>;
    let cands = if named.iter().all(|c| nameable(&c)) {
        named
    } else {
        visible = named.iter().filter(nameable).cloned().collect();
        &visible
    };
    if cands.is_empty() {
        return UNRESOLVED;
    }

    // --- Tier 0: receiver dispatch ---
    if let Some(recv) = receiver_type.filter(|r| !r.is_empty())
        && let Some(id) = receiver_match(cands, recv, &target, source_file_id, ix)
    {
        return exact(id, Basis::Receiver);
    }

    // --- Tier 1: same-file ---
    let same_file: Vec<&Cand> = cands
        .iter()
        .filter(|c| c.file_id == source_file_id)
        .collect();
    if same_file.len() == 1 {
        return exact(same_file[0].id.clone(), Basis::SameFile);
    }
    if same_file.len() > 1 {
        if let Some(id) = arity_unique_match(&same_file, call_arity) {
            return exact(id, Basis::SameFile);
        }
        return AMBIGUOUS;
    }

    // --- Tier 2: import-aware ---
    if let Some(my_imports) = ix.imports_by_file.get(source_file_id)
        && !my_imports.is_empty()
    {
        let import_match = import_aware_candidates(&target, my_imports, cands);
        if import_match.len() == 1 {
            return exact(import_match[0].id.clone(), Basis::Import);
        }
        if import_match.len() > 1 {
            if let Some(id) = arity_unique_match(&import_match, call_arity) {
                return exact(id, Basis::Import);
            }
            return AMBIGUOUS;
        }
        // import_match == [] : imports don't mention this name; fall through.
    }

    // --- Tier 3: same-repo ---
    let same_repo: Vec<&Cand> = cands.iter().filter(|c| c.repo == source_repo).collect();
    if same_repo.len() == 1 {
        return exact(same_repo[0].id.clone(), Basis::SameRepo);
    }
    if same_repo.len() > 1 {
        if let Some(id) = arity_unique_match(&same_repo, call_arity) {
            return exact(id, Basis::SameRepo);
        }
        return AMBIGUOUS;
    }

    // --- Tier 4: global ---
    if cands.len() == 1 {
        return exact(cands[0].id.clone(), Basis::Global);
    }
    let global: Vec<&Cand> = cands.iter().collect();
    if let Some(id) = arity_unique_match(&global, call_arity) {
        return exact(id, Basis::Global);
    }
    AMBIGUOUS
}

/// Resolve and persist edges for one repo; consumes `(file_id, edges)` pairs in order.
pub fn resolve_repo_edges(
    conn: &mut Connection,
    repo: &str,
    edges_by_file: &[(String, Vec<EdgeSignal>)],
) -> rusqlite::Result<Stats> {
    let ix = ResolverIndexes::build(conn, Some(repo))?;

    let mut stats = Stats::default();
    let tx = conn.transaction()?;
    {
        let mut stmt = tx.prepare(RESOLVE_SQL)?;
        for (file_id, edges) in edges_by_file {
            for edge in edges {
                let (target_id, label, basis) = if edge.generic_tier {
                    resolve_generic_edge(
                        &edge.target_name,
                        file_id,
                        &ix,
                        edge.receiver_type.as_deref(),
                        edge.call_arity,
                    )
                } else {
                    resolve_edge(
                        &edge.target_name,
                        file_id,
                        repo,
                        &ix,
                        edge.receiver_type.as_deref(),
                        edge.call_arity,
                    )
                };
                // Resolved edges drop the bare name (queries join via target_id);
                // unresolved/ambiguous keep it so fuzzy matching can still use it.
                let stored_name = if target_id.is_some() {
                    None
                } else {
                    Some(edge.target_name.as_str())
                };
                stmt.execute(rusqlite::params![
                    target_id,
                    stored_name,
                    label.as_str(),
                    basis.map(Basis::as_str),
                    edge.target_name,
                    edge.receiver_type,
                    edge.call_arity,
                    edge.edge_id
                ])?;
                stats.record(label);
            }
        }
    }
    tx.commit()?;
    Ok(stats)
}

/// Parents by type name, each as edge kind and name.
pub(crate) type DeclaredTypes = BTreeMap<String, Vec<(String, String)>>;

/// The types a file declares. Types of one name share a list, in the order
/// `members_of` searches it.
pub(crate) fn declared_types(conn: &Connection, file_id: &str) -> DeclaredTypes {
    let read = || -> rusqlite::Result<DeclaredTypes> {
        let mut stmt = conn.prepare(
            "SELECT s.name, e.kind, COALESCE(e.ref_name, e.target_name)
             FROM symbols s LEFT JOIN edges e
               ON e.source_id = s.id AND e.kind IN ('extends', 'implements', 'embeds')
             WHERE s.file_id = ? AND s.kind NOT IN ('module', 'method', 'function', 'property',
               'variable', 'field', 'constant')
             ORDER BY e.kind, e.rowid",
        )?;
        let mut rows = stmt.query([file_id])?;
        let mut types = DeclaredTypes::new();
        while let Some(row) = rows.next()? {
            let parents = types.entry(row.get(0)?).or_default();
            if let (Some(kind), Some(parent)) = (row.get(1)?, row.get(2)?) {
                parents.push((kind, parent));
            }
        }
        Ok(types)
    };
    read().unwrap_or_default()
}

/// The types that one of two states of a file lacks or gives other parents.
pub(crate) fn changed_types(before: DeclaredTypes, after: DeclaredTypes) -> BTreeSet<String> {
    let known: HashSet<(String, Vec<(String, String)>)> = before.into_iter().collect();
    let new: HashSet<_> = after.into_iter().collect();
    let changed = known.symmetric_difference(&new);
    changed.map(|(name, _)| name.clone()).collect()
}

/// The given types and those that inherit from them, by name in any repository.
fn with_heirs(conn: &Connection, types: &BTreeSet<String>) -> rusqlite::Result<BTreeSet<String>> {
    let mut found = types.clone();
    if types.is_empty() {
        return Ok(found);
    }
    let mut heirs: HashMap<String, Vec<String>> = HashMap::new();
    for (heir, parents) in build_ancestor_index(conn, None)? {
        for parent in parents {
            heirs.entry(parent).or_default().push(heir.clone());
        }
    }
    let mut pending: Vec<String> = types.iter().cloned().collect();
    while let Some(parent) = pending.pop() {
        for heir in heirs.remove(&parent).unwrap_or_default() {
            if found.insert(heir.clone()) {
                pending.push(heir);
            }
        }
    }
    Ok(found)
}

/// Repositories with an import edge into the file.
pub(crate) fn repos_importing(conn: &Connection, file_id: &str) -> rusqlite::Result<Vec<String>> {
    conn.prepare_cached(REPOS_IMPORTING)?
        .query_map([file_id], |r| r.get(0))?
        .collect()
}

/// Re-resolve edges in every repo whose target name is in `changed_target_names`.
pub fn repair_incoming_edges(
    conn: &mut Connection,
    changed_target_names: &[&str],
) -> rusqlite::Result<Stats> {
    repair_edges(conn, changed_target_names, &BTreeSet::new())
}

/// Re-resolve the edges in every repo that a change of these target names and types may affect:
/// the edges with such a name, and the calls on such a type or an heir of one.
pub(crate) fn repair_edges(
    conn: &mut Connection,
    changed_target_names: &[&str],
    changed_types: &BTreeSet<String>,
) -> rusqlite::Result<Stats> {
    let mut stats = Stats::default();
    if changed_target_names.is_empty() && changed_types.is_empty() {
        return Ok(stats);
    }

    let receivers = with_heirs(conn, changed_types)?;

    // ref_name finds resolved edges; target_id IS NULL keeps structurally
    // pinned edges (contains) out of name re-resolution. scip overlay edges
    // keep the importer's own external/unresolved verdicts.
    let rows: Vec<RepairRow> = conn
        .prepare(
            "SELECT e.id AS eid, e.kind AS kind,
                    COALESCE(e.ref_name, e.target_name) AS tname,
                    e.receiver_type AS receiver_type, e.call_arity AS call_arity,
                    f.id AS file_id, f.repo_id AS repo, f.language AS language
             FROM edges e
             JOIN symbols s ON e.source_id = s.id
             JOIN files f ON s.file_id = f.id
             WHERE coalesce(e.source, '') != 'scip'
               AND (e.ref_name IN (SELECT value FROM json_each(?1))
                    OR (e.target_id IS NULL
                        AND e.target_name IN (SELECT value FROM json_each(?1)))
                    OR e.receiver_type IN (SELECT value FROM json_each(?2)))",
        )?
        .query_map(
            [
                json!(changed_target_names).to_string(),
                json!(receivers).to_string(),
            ],
            |r| {
                Ok(RepairRow {
                    edge_id: r.get("eid")?,
                    kind: r.get("kind")?,
                    target_name: r.get("tname")?,
                    receiver_type: r.get("receiver_type")?,
                    call_arity: r.get("call_arity")?,
                    file_id: r.get("file_id")?,
                    repo: r.get("repo")?,
                    language: r.get("language")?,
                })
            },
        )?
        .collect::<rusqlite::Result<_>>()?;
    if rows.is_empty() {
        return Ok(stats);
    }

    // Symbols and imports are keyed globally; members and ancestors stay
    // scoped to the source repo, mirroring resolve_repo_edges.
    let mut ix = ResolverIndexes::unscoped(conn)?;
    let mut repos: Vec<&str> = Vec::new();
    for row in &rows {
        if !repos.contains(&row.repo.as_str()) {
            repos.push(&row.repo);
        }
    }

    // Every verdict is computed before the first write, so the type indexes
    // see the pre-repair edge state.
    let mut updates: Vec<VerdictUpdate> = Vec::new();
    for repo in repos {
        ix.scope_to(conn, repo)?;
        for row in rows.iter().filter(|r| r.repo == repo) {
            let Some(target_name) = row.target_name.as_deref().filter(|t| !t.is_empty()) else {
                continue;
            };
            let verdict =
                if row.kind == "calls" && GENERIC_TIER_LANGUAGES.contains(&row.language.as_str()) {
                    resolve_generic_edge(
                        target_name,
                        &row.file_id,
                        &ix,
                        row.receiver_type.as_deref(),
                        row.call_arity,
                    )
                } else {
                    resolve_edge(
                        target_name,
                        &row.file_id,
                        repo,
                        &ix,
                        row.receiver_type.as_deref(),
                        row.call_arity,
                    )
                };
            stats.record(verdict.1);
            updates.push((verdict, target_name, &row.edge_id));
        }
    }
    store_verdicts(conn, &updates)?;
    Ok(stats)
}

/// A verdict, the name its edge refers to, and the edge id.
type VerdictUpdate<'a> = (Verdict, &'a str, &'a str);

fn store_verdicts(conn: &mut Connection, updates: &[VerdictUpdate]) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    {
        let mut stmt = tx.prepare(REPAIR_SQL)?;
        for ((target_id, label, basis), name, edge_id) in updates {
            let stored_name = target_id.is_none().then_some(name);
            stmt.execute(rusqlite::params![
                target_id,
                stored_name,
                label.as_str(),
                basis.map(Basis::as_str),
                edge_id
            ])?;
        }
    }
    tx.commit()
}

/// Resolve the calls whose receiver has a declared type by that type alone, in every repository.
/// The counts cover the calls made in `repos`; an older index stays as it is.
pub fn resolve_declared_calls(
    conn: &mut Connection,
    workspace: &str,
    repos: &[String],
) -> Result<Stats, String> {
    if !cairn_store::schema::has_type_links(conn) {
        return Ok(Stats::default());
    }
    let calls = declared_calls(conn).map_err(|e| e.to_string())?;
    if calls.is_empty() {
        return Ok(Stats::default());
    }
    let types = TypeIndex::build(conn, workspace)?;
    let mut verdicts: Vec<(&DeclaredCall, Verdict)> = Vec::new();
    let mut name_tier_calls: BTreeMap<&str, Vec<&DeclaredCall>> = BTreeMap::new();
    for call in &calls {
        match declared_verdict(call, &types) {
            Some(verdict) => verdicts.push((call, verdict)),
            None => name_tier_calls.entry(&call.repo).or_default().push(call),
        }
    }
    verdicts.extend(name_verdicts(conn, name_tier_calls).map_err(|e| e.to_string())?);

    let repos: HashSet<&String> = repos.iter().collect();
    let mut stats = Stats::default();
    let mut updates: Vec<VerdictUpdate> = Vec::with_capacity(verdicts.len());
    for (call, verdict) in verdicts {
        if repos.contains(&call.repo) {
            stats.record(verdict.1);
        }
        updates.push((verdict, &call.member, &call.edge_id));
    }
    store_verdicts(conn, &updates).map_err(|e| e.to_string())?;
    Ok(stats)
}

struct DeclaredCall {
    edge_id: String,
    member: String,
    on_this: bool,
    type_name: String,
    module: Option<String>,
    default_import: bool,
    receiver_type: Option<String>,
    call_arity: Option<i64>,
    file_id: String,
    repo: String,
}

fn declared_calls(conn: &Connection) -> rusqlite::Result<Vec<DeclaredCall>> {
    let mut stmt = conn.prepare(
        "SELECT e.id AS edge_id, t.member AS member, t.kind = 'this' AS on_this,
                COALESCE(t.type_name, '') AS type_name, t.module AS module,
                t.default_import AS default_import, e.receiver_type AS receiver_type,
                e.call_arity AS call_arity, f.id AS file_id, f.repo_id AS repo
         FROM type_facts t
         JOIN edges e ON e.id = t.edge_id
         JOIN symbols s ON s.id = e.source_id
         JOIN files f ON f.id = s.file_id
         WHERE t.kind IN ('receiver', 'this') AND t.member IS NOT NULL",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(DeclaredCall {
            edge_id: r.get("edge_id")?,
            member: r.get("member")?,
            on_this: r.get("on_this")?,
            type_name: r.get("type_name")?,
            module: r.get("module")?,
            default_import: r.get("default_import")?,
            receiver_type: r.get("receiver_type")?,
            call_arity: r.get("call_arity")?,
            file_id: r.get("file_id")?,
            repo: r.get("repo")?,
        })
    })?;
    rows.collect()
}

/// The verdict the declared type gives, or None for a call on `this` that the name tiers decide.
fn declared_verdict(call: &DeclaredCall, types: &TypeIndex) -> Option<Verdict> {
    let declared = types.resolve(
        &call.file_id,
        &call.type_name,
        call.module.as_deref(),
        call.default_import,
    );
    if call.on_this {
        let is_abstract = declared.is_some_and(|c| types.is_abstract_on(&c.id, &call.member));
        return is_abstract.then_some(UNRESOLVED);
    }
    let method = declared
        .filter(|t| !t.is_interface && !t.is_abstract)
        .and_then(|class| types.method_run_by(&class.id, &call.member));
    Some(method.map_or(UNRESOLVED, |id| exact(id, Basis::Receiver)))
}

fn name_verdicts<'a>(
    conn: &Connection,
    calls_by_repo: BTreeMap<&str, Vec<&'a DeclaredCall>>,
) -> rusqlite::Result<Vec<(&'a DeclaredCall, Verdict)>> {
    let mut verdicts = Vec::new();
    if calls_by_repo.is_empty() {
        return Ok(verdicts);
    }
    let mut ix = ResolverIndexes::unscoped(conn)?;
    for (repo, calls) in calls_by_repo {
        ix.scope_to(conn, repo)?;
        for call in calls {
            let verdict = resolve_edge(
                &call.member,
                &call.file_id,
                repo,
                &ix,
                call.receiver_type.as_deref(),
                call.call_arity,
            );
            verdicts.push((call, verdict));
        }
    }
    Ok(verdicts)
}

struct RepairRow {
    edge_id: String,
    kind: String,
    target_name: Option<String>,
    receiver_type: Option<String>,
    call_arity: Option<i64>,
    file_id: String,
    repo: String,
    language: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// File and label in line order; a label is "kind Type" or "kind Type.member".
    const SYMBOLS: &[(&str, &str)] = &[
        ("app/src/repo.ts", "class BaseRepo"),
        ("app/src/repo.ts", "method BaseRepo.flush"),
        ("app/src/repo.ts", "class ItemRepo"),
        ("app/src/repo.ts", "method ItemRepo.save"),
        ("app/src/repo.ts", "interface Store"),
        ("app/src/job.ts", "class Job"),
        ("app/src/job.ts", "method Job.start"),
        ("app/src/job.ts", "method Job.log"),
        ("app/src/mailer.ts", "class Mailer"),
        ("app/src/mailer.ts", "method Mailer.send"),
        ("app/src/mailer.ts", "method Mailer.run"),
        ("app/src/service.ts", "class Service"),
        ("app/src/service.ts", "method Service.save"),
        ("lib/src/client.ts", "class Client"),
        ("lib/src/client.ts", "method Client.push"),
    ];

    type StoredTarget = (Option<String>, Option<String>, String, Option<String>);

    struct Store {
        conn: Connection,
        dir: tempfile::TempDir,
    }

    impl Store {
        fn new(has_type_links: bool) -> Self {
            let dir = tempfile::tempdir().expect("temp dir");
            let conn = Connection::open_in_memory().expect("store");
            cairn_store::schema::apply_schema(&conn).expect("schema");
            if has_type_links {
                cairn_store::schema::create_type_links(&conn).expect("type links");
            }
            for repo in ["app", "lib"] {
                std::fs::create_dir(dir.path().join(repo)).expect("repo dir");
                conn.execute(
                    "INSERT INTO repos (id, name, path) VALUES (?1, ?1, ?1)",
                    [repo],
                )
                .expect("repo");
            }
            let store = Self { conn, dir };
            for (path, label) in SYMBOLS {
                let (kind, name) = label.split_once(' ').expect("label");
                store.symbol(name, path, kind, name);
            }
            store
        }

        /// Added below the symbols that are already stored; a member needs its type's name as id.
        fn symbol(&self, id: &str, path: &str, kind: &str, name: &str) {
            let (repo, file) = path.split_once('/').expect("repo path");
            let modifiers = if name == "Job" {
                "[\"abstract\"]"
            } else {
                "[]"
            };
            self.conn
                .execute(
                    "INSERT OR IGNORE INTO files (id, repo_id, path, language)
                     VALUES (?1, ?2, ?3, 'typescript')",
                    [path, repo, file],
                )
                .expect("file");
            self.conn
                .execute(
                    "INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start,
                       column_start, modifiers)
                     VALUES (?1, ?2, ?3, ?4, ?5, (SELECT COUNT(*) FROM symbols), 0, ?6)",
                    [
                        id,
                        path,
                        name.rsplit('.').next().expect("name"),
                        &format!("stem.{name}"),
                        kind,
                        modifiers,
                    ],
                )
                .expect("symbol");
            if let Some((owner, _)) = name.split_once('.') {
                self.conn
                    .execute(
                        "INSERT INTO edges (id, source_id, target_id, kind)
                         VALUES ('in ' || ?2, ?1, ?2, 'contains')",
                        [owner, id],
                    )
                    .expect("contains edge");
            }
        }

        fn fact(&self, kind: &str, source: &str, member: Option<&str>, ty: &str, module: &str) {
            let root = self.dir.path().canonicalize().expect("canonical root");
            let module = module.replace('$', &root.to_string_lossy());
            let edge = member.filter(|_| kind != "abstract").map(|member| {
                let edge = format!("{source} {kind} {ty} {member}");
                self.wrong_call(&edge, source, member);
                edge
            });
            self.conn
                .execute(
                    "INSERT INTO type_facts VALUES (?1, ?2, ?3, 1, 0, ?4, NULLIF(?5, ''),
                       NULLIF(?6, ''), 0, 0)",
                    rusqlite::params![kind, source, edge, member, ty, module],
                )
                .expect("fact");
        }

        /// A call that name matching has already bound to its own caller.
        fn wrong_call(&self, edge: &str, source: &str, member: &str) {
            self.conn
                .execute(
                    "INSERT INTO edges (id, source_id, target_id, kind, resolution,
                       resolution_basis, ref_name)
                     VALUES (?1, ?2, ?2, 'calls', 'exact', 'same_file', ?3)",
                    [edge, source, member],
                )
                .expect("call edge");
        }

        fn resolve(&mut self, repos: &[&str]) -> Stats {
            let workspace = self.dir.path().to_string_lossy().into_owned();
            let repos: Vec<String> = repos.iter().map(|repo| repo.to_string()).collect();
            resolve_declared_calls(&mut self.conn, &workspace, &repos).expect("resolve")
        }

        fn stored(&self, edge: &str) -> StoredTarget {
            self.conn
                .query_row(
                    "SELECT target_id, target_name, resolution, resolution_basis
                     FROM edges WHERE id = ?1",
                    [edge],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .expect("edge")
        }
    }

    fn exact_target(id: &str, basis: &str) -> StoredTarget {
        (Some(id.into()), None, "exact".into(), Some(basis.into()))
    }

    fn unresolved_name(name: &str) -> StoredTarget {
        (None, Some(name.into()), "unresolved".into(), None)
    }

    #[test]
    fn only_a_web_import_resolved_on_windows_is_read_by_its_folders() {
        let conn = Connection::open_in_memory().expect("store");
        conn.execute_batch(
            r"CREATE TABLE files (id TEXT, repo_id TEXT, language TEXT);
              CREATE TABLE imports (file_id TEXT, imported_path TEXT, local_alias TEXT);
              INSERT INTO files VALUES ('ts', 'r', 'typescript'), ('php', 'r', 'php'),
                                       ('dart', 'r', 'dart');
              INSERT INTO imports VALUES
                ('ts', '\\?\C:\ws\web\widgets', 'W'), ('ts', 'odd\name', 'O'),
                ('php', 'App\Models\User', 'U'), ('dart', '\\?\C:\ws\lib\user', 'D');",
        )
        .expect("imports");
        for repo in [None, Some("r")] {
            let (imports, aliases) = build_import_index(&conn, repo).expect("index");
            assert_eq!(imports["ts"], ["//?/C:/ws/web/widgets", r"odd\name"]);
            assert_eq!(aliases["ts"]["W"], "//?/C:/ws/web/widgets");
            assert_eq!(imports["php"], [r"App\Models\User"]);
            assert_eq!(aliases["php"]["U"], r"App\Models\User");
            assert_eq!(imports["dart"], [r"\\?\C:\ws\lib\user"]);
        }
    }

    #[test]
    fn a_declared_type_alone_decides_the_target() {
        const REPO: &str = "$/app/src/repo";
        let mut store = Store::new(true);
        store.fact("extends", "ItemRepo", None, "BaseRepo", "");
        store.fact("abstract", "Job", Some("run"), "", "");
        let calls = [
            ("receiver", "Service.save", "ItemRepo", REPO, "save"),
            ("receiver", "Service.save", "ItemRepo", REPO, "flush"),
            ("receiver", "Service.save", "ItemRepo", REPO, "send"),
            ("receiver", "Service.save", "Mailer", "mail-library", "send"),
            ("receiver", "Service.save", "Store", REPO, "save"),
            ("receiver", "Service.save", "Job", "$/app/src/job", "log"),
            ("this", "Job.start", "Job", "", "run"),
            ("this", "Job.start", "Job", "", "log"),
            ("receiver", "Client.push", "ItemRepo", REPO, "save"),
        ];
        for (kind, source, ty, module, member) in calls {
            store.fact(kind, source, Some(member), ty, module);
        }

        let stats = store.resolve(&["app"]);

        let expected = [
            ("own method", exact_target("ItemRepo.save", "receiver")),
            ("inherited", exact_target("BaseRepo.flush", "receiver")),
            ("name exists elsewhere", unresolved_name("send")),
            ("library type", unresolved_name("send")),
            ("interface", unresolved_name("save")),
            ("body in an abstract class", unresolved_name("log")),
            ("abstract on this", unresolved_name("run")),
            ("ordinary on this", exact_target("Job.log", "same_file")),
            (
                "other repository",
                exact_target("ItemRepo.save", "receiver"),
            ),
        ];
        for ((kind, source, ty, _, member), (case, target)) in calls.iter().zip(expected) {
            let edge = format!("{source} {kind} {ty} {member}");
            assert_eq!(store.stored(&edge), target, "{case}");
        }
        assert_eq!(
            stats,
            Stats {
                exact: 3,
                ambiguous: 0,
                unresolved: 5
            },
            "only calls made in the named repository are counted"
        );
    }

    #[test]
    fn types_that_share_a_name_have_one_parent_order_however_rows_were_added() {
        let cases = [
            (
                "a folder's files come before its subfolders",
                [
                    ("src/z.ts", "extends", "Left"),
                    ("src/a/x.ts", "extends", "Right"),
                ],
                "Left.open",
            ),
            (
                "subfolders in name order",
                [
                    ("src/a/z.ts", "extends", "Left"),
                    ("src/b/x.ts", "extends", "Right"),
                ],
                "Left.open",
            ),
            (
                "a superclass comes before an interface",
                [
                    ("src/a.ts", "implements", "Left"),
                    ("src/b.ts", "extends", "Right"),
                ],
                "Right.open",
            ),
        ];
        for (case, handlers, expected) in cases {
            for added_in_reverse in [false, true] {
                let mut store = Store::new(false);
                store.symbol("Left", "app/src/parents.ts", "class", "Left");
                store.symbol("Left.open", "app/src/parents.ts", "method", "Left.open");
                store.symbol("Right", "app/src/parents.ts", "class", "Right");
                store.symbol("Right.open", "app/src/parents.ts", "method", "Right.open");
                let mut order = handlers;
                if added_in_reverse {
                    order.reverse();
                }
                for (file, kind, parent) in order {
                    let id = format!("Handler in {file}");
                    store.symbol(&id, &format!("app/{file}"), "class", "Handler");
                    store
                        .conn
                        .execute(
                            "INSERT INTO edges (id, source_id, target_name, kind)
                             VALUES (?1 || ' parent', ?1, ?2, ?3)",
                            [id.as_str(), parent, kind],
                        )
                        .expect("heritage edge");
                }
                store.wrong_call("call", "Service.save", "open");
                let call = EdgeSignal {
                    edge_id: "call".into(),
                    target_name: "open".into(),
                    receiver_type: Some("Handler".into()),
                    call_arity: None,
                    generic_tier: false,
                };

                let calls = [("app/src/service.ts".to_string(), vec![call])];
                resolve_repo_edges(&mut store.conn, "app", &calls).expect("resolve");

                assert_eq!(
                    store.stored("call"),
                    exact_target(expected, "receiver"),
                    "{case}, added in reverse: {added_in_reverse}"
                );
            }
        }
    }

    #[test]
    fn repositories_that_import_a_file_are_found_by_its_symbols() {
        let store = Store::new(true);
        let plan = store
            .conn
            .prepare(&format!("EXPLAIN QUERY PLAN {REPOS_IMPORTING}"))
            .expect("prepare")
            .query_map(["app/src/repo.ts"], |r| r.get::<_, String>("detail"))
            .expect("query")
            .collect::<rusqlite::Result<Vec<_>>>()
            .expect("plan");
        assert!(plan[0].contains("idx_edges_target"), "{plan:#?}");
    }

    #[test]
    fn a_changed_type_rechecks_only_calls_on_it_and_its_heirs() {
        let mut store = Store::new(true);
        store
            .conn
            .execute_batch(
                "INSERT INTO edges (id, source_id, target_name, kind) VALUES
                   ('heir', 'ItemRepo', 'BaseRepo', 'extends');
                 INSERT INTO edges (id, source_id, target_name, kind, ref_name, receiver_type) VALUES
                   ('on the type', 'Service.save', 'flush', 'calls', 'flush', 'BaseRepo'),
                   ('on an heir', 'Service.save', 'flush', 'calls', 'flush', 'ItemRepo'),
                   ('elsewhere', 'Service.save', 'flush', 'calls', 'flush', 'Mailer'),
                   ('by name', 'Service.save', 'flush', 'calls', 'flush', NULL);",
            )
            .expect("edges");

        let changed = BTreeSet::from(["BaseRepo".to_string()]);
        let stats = repair_edges(&mut store.conn, &[], &changed).expect("repair");

        assert_eq!((stats.exact, stats.ambiguous, stats.unresolved), (2, 0, 0));
        for edge in ["on the type", "on an heir"] {
            assert_eq!(
                store.stored(edge),
                exact_target("BaseRepo.flush", "receiver"),
                "{edge}"
            );
        }
    }

    #[test]
    fn an_older_index_keeps_its_targets() {
        let mut store = Store::new(false);
        store.wrong_call("call", "Service.save", "save");
        assert_eq!(store.resolve(&["app"]), Stats::default());
        assert_eq!(
            store.stored("call"),
            exact_target("Service.save", "same_file")
        );
    }
}
