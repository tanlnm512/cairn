//! Import-aware edge resolver: exact/ambiguous/unresolved triage over the `.kg` tables.

use std::collections::{HashMap, HashSet};

use cairn_store::conn::SQLITE_IN_CHUNK;
use rusqlite::Connection;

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
fn build_ancestor_index(
    conn: &Connection,
    repo_id: Option<&str>,
) -> rusqlite::Result<HashMap<String, Vec<String>>> {
    let mut anc: HashMap<String, Vec<String>> = HashMap::new();
    let mut rows: Vec<(Option<String>, Option<String>)> = match repo_id {
        Some(repo) => {
            let mut stmt = conn.prepare(
                "SELECT src.name AS child, COALESCE(e.ref_name, e.target_name) AS parent
                 FROM edges e JOIN symbols src ON e.source_id = src.id
                 JOIN files f ON src.file_id = f.id
                 WHERE f.repo_id = ?
                   AND e.kind IN ('extends', 'implements', 'embeds')
                   AND COALESCE(e.ref_name, e.target_name) IS NOT NULL",
            )?;
            stmt.query_map([repo], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        }
        None => {
            let mut stmt = conn.prepare(
                "SELECT src.name AS child, COALESCE(e.ref_name, e.target_name) AS parent
                 FROM edges e JOIN symbols src ON e.source_id = src.id
                 WHERE e.kind IN ('extends', 'implements', 'embeds')
                   AND COALESCE(e.ref_name, e.target_name) IS NOT NULL",
            )?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        }
    };
    for (child, parent) in rows.drain(..) {
        let (Some(child), Some(parent)) = (child, parent) else {
            continue;
        };
        if child.is_empty() || parent.is_empty() {
            continue;
        }
        anc.entry(child).or_default().push(parent);
    }
    Ok(anc)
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

/// Re-resolve edges in every repo whose target name is in `changed_target_names`.
pub fn repair_incoming_edges(
    conn: &mut Connection,
    changed_target_names: &[&str],
) -> rusqlite::Result<Stats> {
    let mut stats = Stats::default();
    if changed_target_names.is_empty() {
        return Ok(stats);
    }

    // ref_name finds resolved edges; target_id IS NULL keeps structurally
    // pinned edges (contains) out of name re-resolution. scip overlay edges
    // keep the importer's own external/unresolved verdicts.
    let mut rows: Vec<RepairRow> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for chunk in changed_target_names.chunks(SQLITE_IN_CHUNK) {
        let placeholders = chunk.iter().map(|_| "?").collect::<Vec<_>>().join(",");
        let sql = format!(
            "SELECT e.id AS eid, e.kind AS kind,
                    COALESCE(e.ref_name, e.target_name) AS tname,
                    e.receiver_type AS receiver_type, e.call_arity AS call_arity,
                    f.id AS file_id, f.repo_id AS repo, f.language AS language
             FROM edges e
             JOIN symbols s ON e.source_id = s.id
             JOIN files f ON s.file_id = f.id
             WHERE coalesce(e.source, '') != 'scip'
               AND (e.ref_name IN ({placeholders})
                    OR (e.target_id IS NULL AND e.target_name IN ({placeholders})))"
        );
        let params: Vec<&dyn rusqlite::ToSql> = chunk
            .iter()
            .chain(chunk.iter())
            .map(|name| name as &dyn rusqlite::ToSql)
            .collect();
        let mut stmt = conn.prepare(&sql)?;
        let mapped = stmt.query_map(params.as_slice(), |r| {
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
        })?;
        for row in mapped {
            let row = row?;
            if seen.insert(row.edge_id.clone()) {
                rows.push(row);
            }
        }
    }
    if rows.is_empty() {
        return Ok(stats);
    }

    // Symbols and imports are keyed globally; members and ancestors stay
    // scoped to the source repo, mirroring resolve_repo_edges.
    let mut ix = ResolverIndexes {
        symbols_by_name: build_symbol_index(conn)?,
        files: build_file_index(conn)?,
        ..ResolverIndexes::default()
    };
    (ix.imports_by_file, ix.aliases_by_file) = build_import_index(conn, None)?;
    let mut repos: Vec<&str> = Vec::new();
    for row in &rows {
        if !repos.contains(&row.repo.as_str()) {
            repos.push(&row.repo);
        }
    }

    // Every verdict is computed before the first write, so the type indexes
    // see the pre-repair edge state.
    let mut updates: Vec<(Verdict, Option<&str>, &str)> = Vec::new();
    for repo in repos {
        ix.members_by_type = build_members_index(conn, Some(repo))?;
        ix.ancestors = build_ancestor_index(conn, Some(repo))?;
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
            let stored_name = if verdict.0.is_some() {
                None
            } else {
                Some(target_name)
            };
            stats.record(verdict.1);
            updates.push((verdict, stored_name, &row.edge_id));
        }
    }

    let tx = conn.transaction()?;
    {
        let mut stmt = tx.prepare(REPAIR_SQL)?;
        for ((target_id, label, basis), stored_name, edge_id) in &updates {
            stmt.execute(rusqlite::params![
                target_id,
                stored_name,
                label.as_str(),
                basis.map(Basis::as_str),
                edge_id
            ])?;
        }
    }
    tx.commit()?;
    Ok(stats)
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
