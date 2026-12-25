//! Type facts, routes and the inferred links from calls on abstract types to their implementations.

use std::collections::{BTreeMap, HashMap, HashSet};

use cairn_parse::model::{Edge, EdgeKind, ParsedFile};
use cairn_store::schema::has_type_links;
use rusqlite::{Connection, params};

use crate::type_index::{Implementation, Implementations, TypeIndex, TypeRef};
pub(crate) use crate::type_index::{Layout, is_machine_path, is_windows_path, names_in};

/// A parsed edge with the ids it was stored under.
pub struct FactSource<'a> {
    pub source_id: &'a str,
    pub edge_id: Option<&'a str>,
    pub edge: &'a Edge,
}

/// No path is longer, so no longer module name leads to a file.
const LONGEST_PATH: usize = 4096;

/// Calls times implementations has no bound of its own, so one small file could fill the disk.
const MAX_INFERRED_LINKS: usize = 200_000;

/// Rows the link step left in the store.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LinkCounts {
    pub routes: usize,
    pub inferred: usize,
    /// The index reached the limit of inferred links and lacks the rest.
    pub is_cut: bool,
}

impl LinkCounts {
    /// What the user must know when inferred links are missing.
    pub fn missing_links_note(&self) -> Option<&'static str> {
        self.is_cut.then_some(
            "Some inferred links are missing: an index holds at most 200,000, \
             taken in order of repository, file path and line.",
        )
    }
}

/// Store the type facts and routes of one file. `symbol_ids` runs parallel to the file's symbols
/// and `abstract_owners` to its abstract members; an older index stays as it is.
pub fn insert_file(
    conn: &Connection,
    pf: &ParsedFile,
    symbol_ids: &[String],
    edges: &[FactSource<'_>],
    abstract_owners: &[Option<String>],
) -> rusqlite::Result<()> {
    let has_facts = !pf.routes.is_empty()
        || !pf.abstract_members.is_empty()
        || edges.iter().any(|source| source.edge.declared.is_some());
    if !has_facts || !has_type_links(conn) {
        return Ok(());
    }
    let mut fact = conn.prepare_cached(
        "INSERT INTO type_facts (kind, source_id, edge_id, line, column, member, type_name, module,
           default_import, type_args) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )?;
    for FactSource {
        source_id,
        edge_id,
        edge,
    } in edges
    {
        let Some(declared) = &edge.declared else {
            continue;
        };
        // Every call stores its module, so one long name would come back with each of them.
        let module = match declared.module.as_deref() {
            Some(module) if module.len() > LONGEST_PATH => Some(""),
            module => module,
        };
        let (kind, member) = match edge.kind {
            EdgeKind::Calls if declared.on_this => ("this", Some(&edge.target_name)),
            EdgeKind::Calls => ("receiver", Some(&edge.target_name)),
            EdgeKind::Extends | EdgeKind::Implements => (edge.kind.as_str(), None),
            _ => continue,
        };
        fact.execute(params![
            kind,
            source_id,
            edge_id,
            edge.line as i64,
            declared.column as i64,
            member,
            declared.name,
            module,
            declared.default_import,
            declared.type_args,
        ])?;
    }
    for (member, owner) in pf.abstract_members.iter().zip(abstract_owners) {
        let Some(owner) = owner else { continue };
        fact.execute(params![
            "abstract",
            owner,
            None::<String>,
            member.line as i64,
            0,
            member.name,
            None::<String>,
            None::<String>,
            false,
            false,
        ])?;
    }
    let mut route_row = conn.prepare_cached(
        "INSERT OR IGNORE INTO routes (handler_id, method, path, line) VALUES (?, ?, ?, ?)",
    )?;
    for route in &pf.routes {
        if let Some(handler) = symbol_ids.get(route.handler) {
            route_row.execute(params![
                handler,
                route.method,
                route.path,
                route.line as i64
            ])?;
        }
    }
    Ok(())
}

/// An import that the parser resolved, or tried to resolve, to a file on disk.
pub(crate) struct StoredImport {
    pub file_id: String,
    pub repo: String,
    pub path: String,
    pub module: String,
}

pub(crate) fn stored_imports(conn: &Connection) -> rusqlite::Result<Vec<StoredImport>> {
    // A canonical Windows path starts with `\`.
    let mut sql = "SELECT f.id, f.repo_id, f.path, i.imported_path AS module
         FROM imports i JOIN files f ON f.id = i.file_id
         WHERE (f.language IN ('typescript', 'javascript', 'dart')
                AND (i.imported_path LIKE '.%' OR i.imported_path LIKE '/%'
                     OR i.imported_path LIKE '\\%'))
            OR f.language = 'objc'"
        .to_string();
    // A `require` leaves no import row, only the module of the types it brings.
    if has_type_links(conn) {
        sql.push_str(
            " UNION SELECT f.id, f.repo_id, f.path, t.module
              FROM type_facts t JOIN symbols s ON s.id = t.source_id
              JOIN files f ON f.id = s.file_id
              WHERE t.module LIKE '.%' OR t.module LIKE '/%' OR t.module LIKE '\\%'",
        );
    }
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |r| {
        Ok(StoredImport {
            file_id: r.get(0)?,
            repo: r.get(1)?,
            path: r.get(2)?,
            module: r.get(3)?,
        })
    })?;
    rows.collect()
}

/// Replace every inferred link with those the stored facts give now. Runs after SCIP, whose exact
/// call sites get none; an older index stays as it is and counts zero.
pub fn rebuild(conn: &Connection, workspace: &str) -> Result<LinkCounts, String> {
    if !has_type_links(conn) {
        return Ok(LinkCounts::default());
    }
    let calls = declared_calls(conn).map_err(|e| e.to_string())?;
    let paths = absolute_modules(conn).map_err(|e| e.to_string())?;
    let types;
    let mut links = Vec::new();
    let mut is_cut = false;
    let mut portable = Vec::new();
    if !calls.is_empty() || !paths.is_empty() {
        types = TypeIndex::build(conn, workspace)?;
        (links, is_cut) = infer_links(conn, &calls, &types).map_err(|e| e.to_string())?;
        portable = paths
            .into_iter()
            .filter_map(|(fact, module)| Some((fact, types.portable_module(&module)?)))
            .collect();
    }
    let (routes, inferred) = store_step(conn, &links, &portable).map_err(|e| e.to_string())?;
    Ok(LinkCounts {
        routes,
        inferred,
        is_cut,
    })
}

/// Row id and module of the facts whose module is still a path on this machine.
fn absolute_modules(conn: &Connection) -> rusqlite::Result<Vec<(i64, String)>> {
    let mut stmt = conn.prepare("SELECT rowid, module FROM type_facts WHERE module IS NOT NULL")?;
    let mut rows = stmt.query([])?;
    let mut found = Vec::new();
    while let Some(row) = rows.next()? {
        let module: String = row.get(1)?;
        if is_machine_path(&module) {
            found.push((row.get(0)?, module));
        }
    }
    Ok(found)
}

struct DeclaredCall {
    source_id: String,
    file_id: String,
    line: i64,
    column: i64,
    member: String,
    on_this: bool,
    type_name: String,
    module: Option<String>,
    default_import: bool,
    type_args: bool,
}

struct InferredLink<'a> {
    call: &'a DeclaredCall,
    type_id: String,
    implementation: Implementation<'a>,
}

fn declared_calls(conn: &Connection) -> rusqlite::Result<Vec<DeclaredCall>> {
    let mut stmt = conn.prepare(
        "SELECT t.source_id AS source_id, s.file_id AS file_id, t.line AS line,
                t.column AS column_no, t.member AS member, t.kind = 'this' AS on_this,
                t.type_name AS type_name, t.module AS module, t.default_import AS default_import,
                t.type_args AS type_args
         FROM type_facts t JOIN symbols s ON s.id = t.source_id JOIN files f ON f.id = s.file_id
         WHERE t.kind IN ('receiver', 'this') AND t.member IS NOT NULL AND t.type_name IS NOT NULL
         ORDER BY f.repo_id, f.path, t.line, t.column, t.member, t.type_name, t.module, t.kind",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(DeclaredCall {
            source_id: r.get("source_id")?,
            file_id: r.get("file_id")?,
            line: r.get("line")?,
            column: r.get("column_no")?,
            member: r.get("member")?,
            on_this: r.get("on_this")?,
            type_name: r.get("type_name")?,
            module: r.get("module")?,
            default_import: r.get("default_import")?,
            type_args: r.get("type_args")?,
        })
    })?;
    rows.collect()
}

/// The links of the calls, in call order up to the limit, and whether the limit cut any off.
fn infer_links<'a>(
    conn: &Connection,
    calls: &'a [DeclaredCall],
    types: &'a TypeIndex,
) -> rusqlite::Result<(Vec<InferredLink<'a>>, bool)> {
    let settled = calls_settled_by_scip(conn, calls)?;
    let mut implementations = Implementations::new(types);
    let mut known: HashMap<(String, &str), Vec<Implementation>> = HashMap::new();
    let mut links = Vec::new();
    for (position, call) in calls.iter().enumerate() {
        if settled.contains(&position) {
            continue;
        }
        let Some(declared) = abstract_receiver(call, types) else {
            continue;
        };
        let methods = known
            .entry((declared.id.clone(), &call.member))
            .or_insert_with(|| implementations.of(&declared.id, &call.member));
        let room = MAX_INFERRED_LINKS - links.len();
        let linked = methods.iter().take(room);
        links.extend(linked.map(|implementation| InferredLink {
            call,
            type_id: declared.id.clone(),
            implementation: *implementation,
        }));
        if methods.len() > room {
            return Ok((links, true));
        }
    }
    Ok((links, false))
}

/// The interface or abstract class whose implementations decide what the call runs.
fn abstract_receiver(call: &DeclaredCall, types: &TypeIndex) -> Option<TypeRef> {
    if call.type_args {
        return None;
    }
    let declared = types.resolve(
        &call.file_id,
        &call.type_name,
        call.module.as_deref(),
        call.default_import,
    )?;
    let open = declared.is_interface || declared.is_abstract;
    let bound_on_this = call.on_this && !types.is_abstract_on(&declared.id, &call.member);
    (open && !bound_on_this).then_some(declared)
}

type Place = (i64, i64);

/// Places where the SCIP index mentions one name in one file; true when it gives an exact target.
type ScipSites = BTreeMap<Place, bool>;

fn calls_settled_by_scip(
    conn: &Connection,
    calls: &[DeclaredCall],
) -> rusqlite::Result<HashSet<usize>> {
    let sites = scip_sites(conn)?;
    let mut settled = HashSet::new();
    if sites.is_empty() {
        return Ok(settled);
    }
    let mut calls_by_name: HashMap<(String, String), Vec<(Place, usize)>> = HashMap::new();
    for (position, call) in calls.iter().enumerate() {
        calls_by_name
            .entry((call.file_id.clone(), call.member.clone()))
            .or_default()
            .push(((call.line, call.column), position));
    }
    for (name, named_calls) in calls_by_name {
        if let Some(sites) = sites.get(&name) {
            settled.extend(calls_on_exact_sites(&named_calls, sites.clone()));
        }
    }
    Ok(settled)
}

fn scip_sites(conn: &Connection) -> rusqlite::Result<HashMap<(String, String), ScipSites>> {
    let mut stmt = conn.prepare(
        "SELECT s.file_id, e.target_name, e.line, e.column,
                COALESCE(e.resolution = 'exact' AND e.target_id IS NOT NULL, 0)
         FROM edges e JOIN symbols s ON s.id = e.source_id
         WHERE e.source = 'scip' AND e.kind IN ('calls', 'references')
           AND e.target_name IS NOT NULL AND e.line IS NOT NULL AND e.column IS NOT NULL",
    )?;
    let mut rows = stmt.query([])?;
    let mut sites: HashMap<(String, String), ScipSites> = HashMap::new();
    while let Some(row) = rows.next()? {
        let descriptor: String = row.get(1)?;
        let is_exact: bool = row.get(4)?;
        *sites
            .entry((row.get(0)?, called_name(&descriptor).to_string()))
            .or_default()
            .entry((row.get(2)?, row.get(3)?))
            .or_default() |= is_exact;
    }
    Ok(sites)
}

/// The bare name in a stored SCIP name such as `OrderRepo#save` or `OrderRepo#save(+1`.
fn called_name(descriptor: &str) -> &str {
    let member = descriptor.rsplit('#').next().unwrap_or(descriptor);
    member.split('(').next().unwrap_or(member).trim_matches('`')
}

/// The calls, given in place order, that stand on an exact site.
fn calls_on_exact_sites(calls: &[(Place, usize)], mut open: ScipSites) -> Vec<usize> {
    let mut exact = Vec::new();
    let mut settle = |site: Option<bool>, call: usize| {
        if site == Some(true) {
            exact.push(call);
        }
    };
    let mut unplaced = Vec::new();
    for &(place, call) in calls {
        match open.remove(&place) {
            Some(is_exact) => settle(Some(is_exact), call),
            None => unplaced.push((place, call)),
        }
    }
    // A call broken over lines is stored at its first line, with the column of the name below it.
    unplaced.retain(|&((line, column), call)| {
        let below = open.range((line + 1, 0)..).next().map(|(&place, _)| place);
        let Some(place) = below.filter(|&(_, site_column)| site_column == column) else {
            return true;
        };
        settle(open.remove(&place), call);
        false
    });
    // Facts count columns in bytes and an index may not, so only the order on the line is certain.
    for line_calls in unplaced.chunk_by(|((a, _), _), ((b, _), _)| a == b) {
        let line = line_calls[0].0.0;
        let line_sites: Vec<bool> = open
            .range((line, 0)..(line + 1, 0))
            .map(|(_, &is_exact)| is_exact)
            .collect();
        if line_sites.len() == line_calls.len() {
            for (&(_, call), is_exact) in line_calls.iter().zip(line_sites) {
                settle(Some(is_exact), call);
            }
        }
    }
    exact
}

/// Swap the stored links in one step, so a reader never sees the table empty; returns the stored
/// routes and links.
fn store_step(
    conn: &Connection,
    links: &[InferredLink<'_>],
    modules: &[(i64, String)],
) -> rusqlite::Result<(usize, usize)> {
    conn.execute_batch("SAVEPOINT inferred_links")?;
    match write_modules(conn, modules).and_then(|()| write_links(conn, links)) {
        Ok(counts) => conn
            .execute_batch("RELEASE inferred_links")
            .map(|()| counts),
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK TO inferred_links; RELEASE inferred_links;");
            Err(e)
        }
    }
}

fn write_modules(conn: &Connection, modules: &[(i64, String)]) -> rusqlite::Result<()> {
    let mut stmt = conn.prepare("UPDATE type_facts SET module = ?2 WHERE rowid = ?1")?;
    for (fact, module) in modules {
        stmt.execute(params![fact, module])?;
    }
    Ok(())
}

fn write_links(conn: &Connection, links: &[InferredLink<'_>]) -> rusqlite::Result<(usize, usize)> {
    conn.execute("DELETE FROM inferred_links", [])?;
    let mut stmt = conn.prepare(
        "INSERT OR IGNORE INTO inferred_links
           (source_id, line, column, member, target_id, type_id, impl_id)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )?;
    let mut inferred = 0;
    for link in links {
        inferred += stmt.execute(params![
            link.call.source_id,
            link.call.line,
            link.call.column,
            link.call.member,
            link.implementation.method_id,
            link.type_id,
            link.implementation.class_id,
        ])?;
    }
    let routes: i64 = conn.query_row("SELECT COUNT(*) FROM routes", [], |r| r.get(0))?;
    Ok((routes as usize, inferred))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cairn_parse::model::{Route, Symbol};
    use cairn_parse::parser_web::WebParser;

    const REPO: &str = "export interface OrderRepo { save(): void; }\n";

    /// Line, column and whether the SCIP edge there is exact.
    type ScipPlace = (i64, i64, bool);

    struct Store {
        conn: Connection,
        dir: tempfile::TempDir,
    }

    impl Store {
        /// Parse and store TypeScript files; the id of a symbol is its qualified name.
        fn new(files: &[(&str, &str)], has_type_links: bool) -> Self {
            let dir = tempfile::tempdir().expect("temp dir");
            let conn = Connection::open_in_memory().expect("store");
            cairn_store::schema::apply_schema(&conn).expect("schema");
            if has_type_links {
                cairn_store::schema::create_type_links(&conn).expect("type links");
            }
            conn.execute(
                "INSERT INTO repos (id, name, path) VALUES ('app', 'app', 'app')",
                [],
            )
            .expect("repo");
            let root = dir.path().canonicalize().expect("canonical root");
            for (path, source) in files {
                let path = root.join("app").join(path);
                std::fs::create_dir_all(path.parent().expect("folder")).expect("folders");
                std::fs::write(path, source).expect("source file");
            }
            let store = Self { conn, dir };
            for (path, _) in files {
                let parsed = WebParser::typescript()
                    .parse_file(&root.join("app").join(path))
                    .expect("parse");
                store.insert(path, &parsed);
            }
            store
        }

        fn insert(&self, path: &str, parsed: &ParsedFile) {
            self.conn
                .execute(
                    "INSERT INTO files (id, repo_id, path, language)
                     VALUES (?1, 'app', ?1, 'typescript')",
                    [path],
                )
                .expect("file");
            for symbol in &parsed.symbols {
                self.conn
                    .execute(
                        "INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start,
                           line_end, column_start, modifiers) VALUES (?1, ?2, ?3, ?1, ?4, ?5, ?6, 0, ?7)",
                        params![
                            symbol.qualified_name,
                            path,
                            symbol.name,
                            symbol.kind,
                            symbol.line_start as i64,
                            symbol.line_end as i64,
                            serde_json::to_string(&symbol.modifiers).expect("modifiers"),
                        ],
                    )
                    .expect("symbol");
            }
            let ids: Vec<String> = parsed.symbols.iter().map(id_of).collect();
            for id in &ids {
                let owner = id.rsplit_once('.').map(|(owner, _)| owner.to_string());
                if let Some(owner) = owner.filter(|owner| ids.contains(owner)) {
                    self.conn
                        .execute(
                            "INSERT INTO edges (id, source_id, target_id, kind)
                             VALUES ('in ' || ?2, ?1, ?2, 'contains')",
                            [&owner, id],
                        )
                        .expect("contains edge");
                }
            }
            let stored: Vec<(String, String, &Edge)> = parsed
                .edges
                .iter()
                .enumerate()
                .map(|(n, edge)| {
                    let source = parsed
                        .symbols
                        .iter()
                        .filter(|s| s.name == edge.source_name)
                        .find(|s| (s.line_start..=s.line_end).contains(&edge.line))
                        .expect("edge owner");
                    (id_of(source), format!("{path} {n}"), edge)
                })
                .collect();
            for (source, id, edge) in &stored {
                self.conn
                    .execute(
                        "INSERT INTO edges (id, source_id, target_name, kind, line, source)
                         VALUES (?1, ?2, ?3, ?4, ?5, 'tree_sitter')",
                        params![
                            id,
                            source,
                            edge.target_name,
                            edge.kind.as_str(),
                            edge.line as i64
                        ],
                    )
                    .expect("edge");
            }
            let sources: Vec<FactSource> = stored
                .iter()
                .map(|(source_id, edge_id, edge)| FactSource {
                    source_id,
                    edge_id: Some(edge_id),
                    edge,
                })
                .collect();
            let owners: Vec<Option<String>> = parsed
                .abstract_members
                .iter()
                .map(|member| {
                    let owner = parsed.symbols.iter().find(|s| s.name == member.owner);
                    owner.map(id_of)
                })
                .collect();
            insert_file(&self.conn, parsed, &ids, &sources, &owners).expect("facts");
        }

        /// Replace the calls of a file as a SCIP import does.
        fn cover(&self, path: &str, source: &str, sites: &[ScipPlace]) {
            self.conn
                .execute(
                    "DELETE FROM edges WHERE kind = 'calls' AND source_id IN
                       (SELECT id FROM symbols WHERE file_id = ?1)",
                    [path],
                )
                .expect("delete calls");
            for (line, column, is_exact) in sites {
                self.conn
                    .execute(
                        "INSERT INTO edges (id, source_id, target_id, target_name, kind, line,
                           column, resolution, source)
                         VALUES (?1 || ' ' || ?3 || ' ' || ?4, ?1, ?2, 'OrderRepo#save', 'calls',
                           ?3, ?4, ?5, 'scip')",
                        params![
                            source,
                            is_exact.then_some(source),
                            line,
                            column,
                            if *is_exact { "exact" } else { "unresolved" },
                        ],
                    )
                    .expect("scip edge");
            }
        }

        fn rebuild(&self) -> LinkCounts {
            rebuild(&self.conn, &self.dir.path().to_string_lossy()).expect("rebuild")
        }

        /// "caller:line -> method via type, class".
        fn links(&self) -> Vec<String> {
            self.conn
                .prepare(
                    "SELECT source_id || ':' || line || ' -> ' || target_id || ' via ' || type_id
                       || ', ' || impl_id
                     FROM inferred_links ORDER BY source_id, line, column, target_id",
                )
                .expect("prepare")
                .query_map([], |r| r.get(0))
                .expect("query")
                .collect::<rusqlite::Result<_>>()
                .expect("links")
        }

        fn modules(&self) -> Vec<String> {
            self.conn
                .prepare(
                    "SELECT DISTINCT module FROM type_facts WHERE module <> '' ORDER BY module",
                )
                .expect("prepare")
                .query_map([], |r| r.get(0))
                .expect("query")
                .collect::<rusqlite::Result<_>>()
                .expect("modules")
        }

        fn count(&self, sql: &str) -> i64 {
            self.conn.query_row(sql, [], |r| r.get(0)).expect("count")
        }
    }

    fn id_of(symbol: &Symbol) -> String {
        symbol.qualified_name.clone().expect("qualified name")
    }

    fn inferred(count: usize) -> LinkCounts {
        LinkCounts {
            inferred: count,
            ..LinkCounts::default()
        }
    }

    #[test]
    fn an_interface_call_links_each_method_an_implementation_runs_once() {
        let store = Store::new(
            &[
                ("src/repo.ts", REPO),
                (
                    "src/base.ts",
                    "export class Base { save() {} }\nexport class Lookalike { save() {} }\n",
                ),
                (
                    "src/wide.ts",
                    "import { OrderRepo } from './repo';\nexport interface Wide extends OrderRepo {}\nexport class Own implements Wide { save() {} }\nexport class Child extends Own {}\n",
                ),
                (
                    "src/z.ts",
                    "import { OrderRepo } from './repo';\nimport { Base } from './base';\nexport class Late extends Base implements OrderRepo {}\n",
                ),
                (
                    "src/m.ts",
                    "import { OrderRepo } from './repo';\nimport { Base } from './base';\nexport class Early extends Base implements OrderRepo {}\n",
                ),
                (
                    "src/a.ts",
                    "import { Own } from './wide';\nexport class First extends Own {}\n",
                ),
                (
                    "src/service.ts",
                    "import { OrderRepo } from './repo';\nclass Service {\n  constructor(private repo: OrderRepo) {}\n  create() { this.repo.save(); this.repo.drop(); }\n}\n",
                ),
            ],
            true,
        );

        assert_eq!(store.rebuild(), inferred(2));

        let expected = [
            "service.Service.create:4 -> base.Base.save via repo.OrderRepo, m.Early",
            "service.Service.create:4 -> wide.Own.save via repo.OrderRepo, wide.Own",
        ];
        assert_eq!(store.links(), expected);
        assert_eq!(store.rebuild(), inferred(2), "a second run replaces");
        assert_eq!(store.links(), expected);
    }

    #[test]
    fn an_abstract_class_links_its_own_body_and_its_overrides() {
        let store = Store::new(
            &[
                (
                    "src/job.ts",
                    "export abstract class Job {\n  abstract run(): void;\n  log() {}\n  start() { this.run(); this.log(); }\n}\nexport class Mail extends Job { run() {} log() {} }\nexport class Sync extends Job { run() {} }\n",
                ),
                (
                    "src/runner.ts",
                    "import { Job } from './job';\nfunction go(job: Job) {\n  job.run();\n  job.log();\n}\n",
                ),
            ],
            true,
        );

        store.rebuild();

        assert_eq!(
            store.links(),
            [
                "job.Job.start:4 -> job.Mail.run via job.Job, job.Mail",
                "job.Job.start:4 -> job.Sync.run via job.Job, job.Sync",
                "runner.go:3 -> job.Mail.run via job.Job, job.Mail",
                "runner.go:3 -> job.Sync.run via job.Job, job.Sync",
                "runner.go:4 -> job.Job.log via job.Job, job.Job",
                "runner.go:4 -> job.Mail.log via job.Job, job.Mail",
            ]
        );
    }

    #[test]
    fn a_receiver_that_is_generic_concrete_or_not_implemented_gives_no_link() {
        let store = Store::new(
            &[(
                "src/all.ts",
                "interface Generic<T> { save(t: T): void }\nabstract class Shape<T> { abstract save(t: T): void }\ninterface Used { save(): void }\nclass Users implements Generic<string>, Used { save() {} }\nclass Round extends Shape<string> { save() {} }\ninterface Unused { save(): void }\nclass Plain { save() {} }\nclass Special extends Plain { save() {} }\nfunction go(a: Generic<string>, b: Shape<string>, c: Unused, d: Plain, e: Used) {\n  a.save(''); b.save(''); c.save(); d.save(); e.save();\n}\n",
            )],
            true,
        );
        assert_eq!(store.rebuild(), inferred(1));
        assert_eq!(
            store.links(),
            ["all.go:10 -> all.Users.save via all.Used, all.Users"]
        );
    }

    #[test]
    fn a_call_with_an_exact_scip_edge_has_no_inferred_link() {
        const SERVICE: &str = "import { OrderRepo } from './repo';\nfunction go(a: OrderRepo, b: OrderRepo) {\n  a.save();\n  a.save(); b.save();\n  /* é */ a.save(); b.save();\n  a\n    .save();\n}\n";
        const CALLS_BY_LINE: [i64; 4] = [3, 4, 5, 6];
        let every_site = [
            (3, 4, true),
            (4, 4, true),
            (4, 14, true),
            (5, 12, true),
            (5, 22, true),
            (7, 5, true),
        ];
        let cases: &[(&str, &[ScipPlace], [i64; 4])] = &[
            ("no SCIP edge", &[], [1, 2, 2, 1]),
            ("every call exact", &every_site, [0, 0, 0, 0]),
            (
                "one call on the line, another column",
                &[(3, 9, true)],
                [0, 2, 2, 1],
            ),
            (
                "the column picks one of two calls",
                &[(4, 14, true)],
                [1, 1, 2, 1],
            ),
            (
                "the order picks one of two calls after a wide character",
                &[(5, 12, false), (5, 22, true)],
                [1, 2, 1, 1],
            ),
            (
                "SCIP without a target",
                &[(3, 4, false), (7, 5, false)],
                [1, 2, 2, 1],
            ),
        ];
        for (case, sites, expected) in cases {
            let store = Store::new(
                &[
                    ("src/repo.ts", REPO),
                    (
                        "src/sql.ts",
                        "import { OrderRepo } from './repo';\nexport class Sql implements OrderRepo { save() {} }\n",
                    ),
                    ("src/service.ts", SERVICE),
                ],
                true,
            );
            store.cover("src/service.ts", "service.go", sites);
            store.rebuild();
            let kept = CALLS_BY_LINE.map(|line| {
                store.count(&format!(
                    "SELECT COUNT(*) FROM inferred_links WHERE line = {line}"
                ))
            });
            assert_eq!(kept, *expected, "{case}");
        }
    }

    fn route(path: &str) -> Route {
        Route {
            method: "GET".to_string(),
            path: path.to_string(),
            line: 2,
            handler: 1,
        }
    }

    fn controller() -> ParsedFile {
        let symbol = |name: &str, qualified: &str| Symbol {
            name: name.to_string(),
            kind: "method".to_string(),
            qualified_name: Some(qualified.to_string()),
            ..Symbol::default()
        };
        ParsedFile {
            symbols: vec![symbol("Items", "Items"), symbol("list", "Items.list")],
            routes: vec![route("/items"), route("/all")],
            ..ParsedFile::default()
        }
    }

    #[test]
    fn links_survive_a_move_of_the_workspace() {
        let mut store = Store::new(
            &[
                ("src/repo.ts", REPO),
                (
                    "src/sql.ts",
                    "import { OrderRepo } from './repo';\nexport class Sql implements OrderRepo { save() {} }\n",
                ),
                (
                    "src/service.ts",
                    "import { OrderRepo } from './repo';\nimport { Gone } from './gone';\nimport { Library } from 'orders/repo';\nfunction go(a: OrderRepo, b: Gone, c: Library) { a.save(); b.save(); c.save(); }\n",
                ),
            ],
            true,
        );
        let expected = ["service.go:4 -> sql.Sql.save via repo.OrderRepo, sql.Sql"];
        store.rebuild();
        assert_eq!(store.links(), expected);
        assert_eq!(
            store.modules(),
            ["./gone", "//app/src/repo", "orders/repo"],
            "only a module found in the workspace changes its form"
        );

        let moved = tempfile::tempdir().expect("temp dir");
        std::fs::rename(store.dir.path().join("app"), moved.path().join("app")).expect("move");
        store.dir = moved;
        store.rebuild();

        assert_eq!(store.links(), expected);
        assert_eq!(store.modules(), ["./gone", "//app/src/repo", "orders/repo"]);
    }

    #[test]
    fn an_import_resolved_on_windows_is_among_the_stored_imports() {
        let store = Store::new(&[("src/a.ts", "export class A {}\n")], true);
        let on_windows = r"\\?\C:\ws\app\src\clock";
        for module in ["rxjs", "./gone", "/ws/app/src/clock", on_windows] {
            store
                .conn
                .execute(
                    "INSERT INTO imports (id, file_id, imported_path) VALUES (?1, 'src/a.ts', ?1)",
                    [module],
                )
                .expect("import");
        }
        let required_on_windows = r"\\?\C:\ws\app\src\timer";
        store
            .conn
            .execute(
                "INSERT INTO type_facts
                 SELECT 'receiver', id, NULL, 1, 0, NULL, NULL, ?1, 0, 0 FROM symbols LIMIT 1",
                [required_on_windows],
            )
            .expect("fact");

        let stored = stored_imports(&store.conn).expect("stored imports");
        let mut modules: Vec<String> = stored.into_iter().map(|import| import.module).collect();
        modules.sort();
        assert_eq!(
            modules,
            [
                "./gone",
                "/ws/app/src/clock",
                on_windows,
                required_on_windows
            ]
        );
    }

    #[test]
    fn routes_are_stored_with_their_handler_and_counted() {
        let store = Store::new(&[], true);
        store.insert("src/items.ts", &controller());
        assert_eq!(
            store.rebuild(),
            LinkCounts {
                routes: 2,
                ..LinkCounts::default()
            }
        );
        let on_handler = "SELECT COUNT(*) FROM routes WHERE handler_id = 'Items.list'
                          AND method = 'GET' AND line = 2 AND path IN ('/items', '/all')";
        assert_eq!(store.count(on_handler), 2);
    }

    /// A class chain below `parent`; the first and the last class have the given bodies.
    fn chain(parent: &str, length: usize, first: &str, last: &str) -> String {
        let below = (1..length).map(|n| {
            let body = if n + 1 == length { last } else { "" };
            format!("class C{n} extends C{} {{ {body} }}\n", n - 1)
        });
        format!("{parent}{{ {first} }}\n{}", below.collect::<String>())
    }

    #[test]
    fn a_called_name_costs_no_look_at_every_class_or_parent() {
        const LONG: usize = 2_000;
        const SHORT: usize = 300;
        const ABSTRACT: &str = "abstract class C0 ";
        let bodies =
            |count: usize| -> String { (0..count).map(|n| format!("m{n}() {{}} ")).collect() };
        let flat = (0..LONG).map(|n| format!("class C{n} implements I {{}}\n"));
        let cases = [
            (
                "names nobody declares",
                chain(ABSTRACT, SHORT, "", ""),
                "C0",
                SHORT,
            ),
            (
                "names of the first class",
                chain(ABSTRACT, SHORT, &bodies(SHORT), ""),
                "C0",
                SHORT,
            ),
            (
                "names of the last class",
                chain(ABSTRACT, SHORT, "", &bodies(SHORT)),
                "C0",
                SHORT,
            ),
            (
                "an interface above the chain",
                format!(
                    "interface I {{}}\n{}",
                    chain("class C0 implements I ", SHORT, "", "")
                ),
                "I",
                SHORT,
            ),
            (
                "classes side by side",
                format!("interface I {{}}\n{}", flat.collect::<String>()),
                "I",
                LONG,
            ),
            (
                "a concrete class",
                chain("class C0 ", LONG, "", ""),
                "C1999",
                LONG,
            ),
        ];
        let mut slow = Vec::new();
        for (case, classes, receiver, names) in cases {
            let time_of_calls_on = |receiver: &str| {
                let calls: String = (0..names).map(|n| format!("r.m{n}(); ")).collect();
                let source =
                    format!("class Alone {{}}\n{classes}function go(r: {receiver}) {{ {calls}}}\n");
                let mut store = Store::new(&[("src/all.ts", &source)], true);
                let workspace = store.dir.path().to_string_lossy().into_owned();
                (0..2)
                    .map(|_| {
                        let started = std::time::Instant::now();
                        crate::resolver::resolve_declared_calls(&mut store.conn, &workspace, &[])
                            .expect("calls");
                        store.rebuild();
                        started.elapsed()
                    })
                    .min()
                    .expect("a time")
            };
            let (related, unrelated) = (time_of_calls_on(receiver), time_of_calls_on("Alone"));
            if related > unrelated * 8 {
                slow.push(format!(
                    "{case}: {related:?}, {unrelated:?} on an unrelated class"
                ));
            }
        }
        assert!(slow.is_empty(), "{slow:#?}");
    }

    #[test]
    fn a_module_name_longer_than_any_path_is_not_stored_with_every_call() {
        let module = format!("./{}", "r".repeat(5_000));
        let service = format!(
            "import {{ OrderRepo }} from '{module}';\nfunction go(repo: OrderRepo) {{ repo.save(); repo.save(); }}\n"
        );
        let store = Store::new(
            &[
                (
                    "src/repo.ts",
                    "export interface OrderRepo { save(): void; }\nexport class Sql implements OrderRepo { save() {} }\n",
                ),
                ("src/service.ts", &service),
            ],
            true,
        );
        assert_eq!(
            store.rebuild(),
            inferred(0),
            "the type is still an imported one"
        );
        assert_eq!(
            store.count("SELECT COALESCE(SUM(LENGTH(module)), 0) FROM type_facts"),
            0
        );
        assert_eq!(
            store.count("SELECT COUNT(*) FROM type_facts WHERE module IS NOT NULL"),
            2
        );
    }

    #[test]
    fn an_older_index_is_left_alone() {
        let store = Store::new(
            &[(
                "src/all.ts",
                "interface Repo { save(): void }\nclass Sql implements Repo { save() {} }\nfunction go(repo: Repo) { repo.save(); }\n",
            )],
            false,
        );
        store.insert("src/items.ts", &controller());
        assert_eq!(store.rebuild(), LinkCounts::default());
        assert!(!has_type_links(&store.conn));
    }
}
