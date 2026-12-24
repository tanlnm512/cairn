//! Inferred links and stored routes: reads, section text and the older-index note.

use cairn_store::schema::has_type_links;
use rusqlite::{Connection, OptionalExtension, Row};

use super::escape_like;
use crate::tools_nav::is_test_symbol;

/// Rows a text section shows before it is cut.
pub(super) const SECTION_ROWS: usize = 20;

const OLDER_INDEX_NOTE: &str =
    "This index has no routes or inferred links. Run `cairn index` to add them.";

const IS_WEB_FILE: &str = "f.language IN ('typescript', 'javascript')";

/// One call site joined to one method that may run there, because the receiver's declared type is
/// an interface or an abstract class.
#[derive(Clone, Debug)]
pub struct InferredCall {
    pub caller_id: String,
    pub caller_name: String,
    pub caller_kind: String,
    pub file_path: String,
    pub repo: String,
    pub line: i64,
    pub column: i64,
    pub member: String,
    pub target_id: String,
    /// `Class.name` of the method that may run.
    pub method: String,
    pub target_path: String,
    pub target_line: Option<i64>,
    pub type_name: String,
    /// The declared type is an abstract class, not an interface.
    pub abstract_type: bool,
    pub implementer: String,
    /// The class that declares the method, when it is not the implementer.
    pub inherited_from: Option<String>,
    /// The implementer stands in a test file.
    pub test: bool,
}

impl InferredCall {
    pub fn reason(&self) -> String {
        // An abstract class can carry the method body itself; it does not extend itself.
        let relation = if self.abstract_type && self.implementer != self.type_name {
            "extended by"
        } else {
            "implemented by"
        };
        let inherited = self
            .inherited_from
            .as_ref()
            .map(|class| format!(", inherited from {class}"))
            .unwrap_or_default();
        format!(
            "via {}, {relation} {}{inherited}",
            self.type_name, self.implementer
        )
    }
}

const RUNS_ONE_OF: &str = "l.target_id IN (SELECT value FROM json_each(?1))";
const MADE_BY: &str = "l.source_id = ?1";

/// Inferred calls that may run one of `target_ids`; test implementations come last.
pub fn inferred_callers(
    conn: &Connection,
    target_ids: &[String],
) -> rusqlite::Result<Vec<InferredCall>> {
    inferred_calls(
        conn,
        RUNS_ONE_OF,
        &serde_json::json!(target_ids).to_string(),
    )
}

/// Inferred calls made by `source_id`; test implementations come last.
pub fn inferred_callees(conn: &Connection, source_id: &str) -> rusqlite::Result<Vec<InferredCall>> {
    inferred_calls(conn, MADE_BY, source_id)
}

fn inferred_calls_sql(filter: &str) -> String {
    format!(
        "SELECT s.id AS caller_id, s.name AS caller_name, s.kind AS caller_kind, \
         sf.path AS file_path, sf.repo_id AS repo, l.line AS line, l.\"column\" AS column_no, \
         l.member AS member, m.id AS target_id, m.name AS method_name, mf.path AS target_path, \
         m.line_start AS target_line, t.name AS type_name, t.kind != 'interface' AS abstract_type, \
         i.name AS implementer, i.id AS implementer_id, xf.path AS implementer_path, \
         o.id AS owner_id, o.name AS owner_name \
         FROM inferred_links l \
         JOIN symbols s ON s.id = l.source_id JOIN files sf ON sf.id = s.file_id \
         JOIN symbols m ON m.id = l.target_id JOIN files mf ON mf.id = m.file_id \
         JOIN symbols t ON t.id = l.type_id \
         JOIN symbols i ON i.id = l.impl_id JOIN files xf ON xf.id = i.file_id \
         LEFT JOIN edges c INDEXED BY idx_edges_target ON c.target_id = m.id AND c.kind = 'contains' \
         LEFT JOIN symbols o ON o.id = c.source_id \
         WHERE {filter} \
         ORDER BY sf.repo_id, sf.path, l.line, l.\"column\", s.name, o.name, m.name, \
         mf.repo_id, mf.path, m.line_start"
    )
}

fn inferred_calls(
    conn: &Connection,
    filter: &str,
    value: &str,
) -> rusqlite::Result<Vec<InferredCall>> {
    if !has_type_links(conn) {
        return Ok(Vec::new());
    }
    let mut calls: Vec<InferredCall> = conn
        .prepare(&inferred_calls_sql(filter))?
        .query_map([value], row_inferred_call)?
        .collect::<rusqlite::Result<_>>()?;
    calls.sort_by_key(|call| call.test);
    Ok(calls)
}

fn row_inferred_call(row: &Row<'_>) -> rusqlite::Result<InferredCall> {
    let method_name: String = row.get("method_name")?;
    let owner_id: Option<String> = row.get("owner_id")?;
    let owner_name: Option<String> = row.get("owner_name")?;
    let implementer_id: String = row.get("implementer_id")?;
    let implementer_path: String = row.get("implementer_path")?;
    let method = match &owner_name {
        Some(owner) => format!("{owner}.{method_name}"),
        None => method_name,
    };
    let inherited = owner_id.is_some_and(|id| id != implementer_id);
    Ok(InferredCall {
        caller_id: row.get("caller_id")?,
        caller_name: row.get("caller_name")?,
        caller_kind: row.get("caller_kind")?,
        file_path: row.get("file_path")?,
        repo: row.get("repo")?,
        line: row.get("line")?,
        column: row.get("column_no")?,
        member: row.get("member")?,
        target_id: row.get("target_id")?,
        method,
        target_path: row.get("target_path")?,
        target_line: row.get("target_line")?,
        type_name: row.get("type_name")?,
        abstract_type: row.get("abstract_type")?,
        implementer: row.get("implementer")?,
        inherited_from: owner_name.filter(|_| inherited),
        test: is_test_symbol(&implementer_path, "", "").is_some(),
    })
}

/// The "Inferred" section of a callers answer; empty without rows.
pub fn callers_section(rows: &[InferredCall]) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let mut out = vec![format!(
        "Inferred ({}), calls through an interface or abstract class:",
        rows.len()
    )];
    for call in rows.iter().take(SECTION_ROWS) {
        let test_mark = if call.test { "  [test]" } else { "" };
        out.push(format!(
            "  {}:{}  {} {}  ({})  -> {}{test_mark}",
            call.file_path, call.line, call.caller_kind, call.caller_name, call.repo, call.method
        ));
        out.push(format!("      {}", call.reason()));
    }
    out.extend(cut_line(rows.len()));
    out.join("\n")
}

/// The last line of a section of `total` rows that shows only [`SECTION_ROWS`] of them.
pub(super) fn cut_line(total: usize) -> Option<String> {
    let hidden = total.checked_sub(SECTION_ROWS).filter(|n| *n > 0)?;
    Some(format!("  ... and {hidden} more ({total} in total)"))
}

/// One HTTP route and the method that handles it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredRoute {
    pub method: String,
    pub path: String,
    pub line: i64,
    pub handler_id: String,
}

/// Every route in the index, by file and line of its decorator.
pub fn stored_routes(conn: &Connection) -> rusqlite::Result<Vec<StoredRoute>> {
    if !has_type_links(conn) {
        return Ok(Vec::new());
    }
    conn.prepare(
        "SELECT r.method, r.path, r.line, r.handler_id FROM routes r \
         JOIN symbols s ON s.id = r.handler_id JOIN files f ON f.id = s.file_id \
         ORDER BY f.repo_id, f.path, r.line, r.path, r.method",
    )?
    .query_map([], |row| {
        Ok(StoredRoute {
            method: row.get(0)?,
            path: row.get(1)?,
            line: row.get(2)?,
            handler_id: row.get(3)?,
        })
    })?
    .collect()
}

/// The note for an older index whose TypeScript or JavaScript code could have routes or inferred
/// links; `None` when a new index would add none.
pub fn older_index_note(conn: &Connection) -> Option<&'static str> {
    if has_type_links(conn) {
        return None;
    }
    let sql = format!(
        "SELECT EXISTS(SELECT 1 FROM edges e JOIN symbols s ON s.id = e.source_id \
         JOIN files f ON f.id = s.file_id WHERE e.kind = 'implements' AND {IS_WEB_FILE}) \
         OR EXISTS(SELECT 1 FROM symbols s JOIN files f ON f.id = s.file_id \
         WHERE s.kind = 'class' AND {IS_WEB_FILE} AND (s.modifiers GLOB '*\"abstract\"*' \
         OR s.modifiers GLOB '*\"@Controller[^A-Za-z0-9_$]*'))"
    );
    conn.query_row(&sql, [], |row| row.get::<_, bool>(0))
        .unwrap_or(false)
        .then_some(OLDER_INDEX_NOTE)
}

/// True when one of `names`, looked up as the callers query does, is TypeScript or JavaScript code.
pub fn concerns_web_code(conn: &Connection, names: &[String]) -> bool {
    names
        .iter()
        .any(|name| defined_in_web_code(conn, name).unwrap_or(false))
}

fn defined_in_web_code(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
    let substring = format!("%{}%", escape_like(name));
    for (condition, value) in [
        ("s.name = ?1", name),
        ("s.qualified_name = ?1", name),
        ("s.name LIKE ?1 ESCAPE '\\'", &substring),
    ] {
        let sql = format!(
            "SELECT {IS_WEB_FILE} AS web FROM symbols s JOIN files f ON f.id = s.file_id \
             WHERE {condition} ORDER BY web DESC LIMIT 1"
        );
        let found: Option<Option<bool>> =
            conn.query_row(&sql, [value], |row| row.get(0)).optional()?;
        if let Some(web) = found {
            return Ok(web.unwrap_or(false));
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn older_store(rows: &str) -> Connection {
        let conn = cairn_store::schema::open_initialized(std::path::Path::new(":memory:"))
            .expect("open store");
        conn.execute_batch(
            "INSERT INTO repos (id, name, path) VALUES ('shop', 'shop', '.');
             INSERT INTO files (id, repo_id, path, language) VALUES
                 ('ts', 'shop', 'src/service.ts', 'typescript'),
                 ('js', 'shop', 'src/legacy.js', 'javascript'),
                 ('repo', 'shop', 'src/repo.ts', 'typescript'),
                 ('spec', 'shop', 'src/a.spec.ts', 'typescript'),
                 ('py', 'shop', 'src/tool.py', 'python');",
        )
        .expect("files");
        conn.execute_batch(rows).expect("rows");
        conn
    }

    fn store(rows: &str) -> Connection {
        let conn = older_store("");
        cairn_store::schema::create_type_links(&conn).expect("type links");
        conn.execute_batch(rows).expect("rows");
        conn
    }

    const SHOP: &str = "
        INSERT INTO symbols (id, file_id, name, kind, line_start) VALUES
            ('create', 'ts', 'createOrder', 'method', 3),
            ('list', 'ts', 'listOrders', 'method', 8),
            ('OrderRepo', 'repo', 'OrderRepo', 'interface', 1),
            ('Sql', 'repo', 'SqlOrderRepo', 'class', 2),
            ('Sql.save', 'repo', 'save', 'method', 2),
            ('Memory', 'repo', 'MemoryOrderRepo', 'class', 3),
            ('Memory.save', 'repo', 'save', 'method', 3),
            ('Fake', 'spec', 'FakeOrderRepo', 'class', 1),
            ('Fake.save', 'spec', 'save', 'method', 1),
            ('ItemRepo', 'repo', 'ItemRepo', 'class', 5),
            ('ItemRepo.all', 'repo', 'all', 'method', 6),
            ('Pg', 'repo', 'PgItemRepo', 'class', 7),
            ('Pg.all', 'repo', 'all', 'method', 8),
            ('Base', 'repo', 'BaseRepo', 'class', 9),
            ('Base.all', 'repo', 'all', 'method', 10);
        INSERT INTO edges (id, source_id, target_id, kind) VALUES
            ('c1', 'Sql', 'Sql.save', 'contains'), ('c2', 'Memory', 'Memory.save', 'contains'),
            ('c3', 'Fake', 'Fake.save', 'contains'), ('c4', 'ItemRepo', 'ItemRepo.all', 'contains'),
            ('c5', 'Pg', 'Pg.all', 'contains'), ('c6', 'Base', 'Base.all', 'contains');
        INSERT INTO inferred_links VALUES
            ('create', 4, 10, 'save', 'Fake.save', 'OrderRepo', 'Fake'),
            ('create', 4, 10, 'save', 'Sql.save', 'OrderRepo', 'Sql'),
            ('create', 4, 10, 'save', 'Memory.save', 'OrderRepo', 'Memory'),
            ('list', 9, 10, 'all', 'ItemRepo.all', 'ItemRepo', 'ItemRepo'),
            ('list', 9, 10, 'all', 'Pg.all', 'ItemRepo', 'Pg'),
            ('list', 9, 10, 'all', 'Base.all', 'OrderRepo', 'Sql');";

    fn ids(values: &[&str]) -> Vec<String> {
        values.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn callers_section_lists_real_implementations_first_with_their_reasons() {
        let conn = store(SHOP);
        let save = inferred_callers(&conn, &ids(&["Fake.save", "Sql.save", "Memory.save"]))
            .expect("callers of save");
        assert_eq!(
            callers_section(&save),
            "Inferred (3), calls through an interface or abstract class:\n\
             \x20 src/service.ts:4  method createOrder  (shop)  -> MemoryOrderRepo.save\n\
             \x20     via OrderRepo, implemented by MemoryOrderRepo\n\
             \x20 src/service.ts:4  method createOrder  (shop)  -> SqlOrderRepo.save\n\
             \x20     via OrderRepo, implemented by SqlOrderRepo\n\
             \x20 src/service.ts:4  method createOrder  (shop)  -> FakeOrderRepo.save  [test]\n\
             \x20     via OrderRepo, implemented by FakeOrderRepo"
        );

        let all: Vec<(String, String)> = inferred_callees(&conn, "list")
            .expect("callees of list")
            .iter()
            .map(|call| (call.method.clone(), call.reason()))
            .collect();
        let expected = [
            (
                "BaseRepo.all",
                "via OrderRepo, implemented by SqlOrderRepo, inherited from BaseRepo",
            ),
            ("ItemRepo.all", "via ItemRepo, implemented by ItemRepo"),
            ("PgItemRepo.all", "via ItemRepo, extended by PgItemRepo"),
        ]
        .map(|(method, reason)| (method.to_string(), reason.to_string()));
        assert_eq!(all, expected);
    }

    #[test]
    fn inferred_calls_find_the_owner_class_by_the_method() {
        let conn = store("");
        for filter in [RUNS_ONE_OF, MADE_BY] {
            let sql = inferred_calls_sql(filter);
            let plan: Vec<String> = conn
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .and_then(|mut stmt| {
                    stmt.raw_query()
                        .mapped(|row| row.get("detail"))
                        .collect::<rusqlite::Result<_>>()
                })
                .expect("plan");
            let owner_lookup = "SEARCH c USING INDEX idx_edges_target (target_id=?)";
            assert!(
                plan.iter().any(|step| step.starts_with(owner_lookup)),
                "{plan:#?}"
            );
        }
    }

    #[test]
    fn callers_section_is_cut_at_twenty_rows_and_states_the_full_count() {
        let conn = store(SHOP);
        let call = inferred_callers(&conn, &ids(&["Sql.save"])).expect("callers")[0].clone();

        let cut = callers_section(&vec![call.clone(); 34]);
        assert!(cut.starts_with("Inferred (34), "), "{cut}");
        assert_eq!(cut.matches("-> SqlOrderRepo.save").count(), 20);
        assert!(cut.ends_with("\n  ... and 14 more (34 in total)"), "{cut}");

        let full = callers_section(&vec![call; 20]);
        assert_eq!(full.matches("-> SqlOrderRepo.save").count(), 20);
        assert!(!full.contains("more ("), "{full}");
        assert_eq!(callers_section(&[]), "");
    }

    #[test]
    fn routes_come_in_file_and_line_order() {
        let conn = store(SHOP);
        conn.execute_batch(
            "INSERT INTO routes VALUES ('list', 'GET', '/orders', 7), ('create', 'POST', '/b', 2),
                 ('create', 'POST', '/a', 2), ('Fake.save', 'PUT', '/z', 9);",
        )
        .expect("routes");
        let labels: Vec<String> = stored_routes(&conn)
            .expect("routes")
            .iter()
            .map(|r| format!("{} {} {}:{}", r.method, r.path, r.handler_id, r.line))
            .collect();
        assert_eq!(
            labels,
            [
                "PUT /z Fake.save:9",
                "POST /a create:2",
                "POST /b create:2",
                "GET /orders list:7",
            ]
        );
    }

    #[test]
    fn older_index_has_no_inferred_rows_and_a_note_only_when_something_is_missing() {
        let class = |file: &str, modifiers: &str| {
            format!(
                "INSERT INTO symbols (id, file_id, name, kind, modifiers)
                     VALUES ('s', '{file}', 'S', 'class', '{modifiers}');"
            )
        };
        let implements = "INSERT INTO edges (id, source_id, target_name, kind)
                              VALUES ('e', 's', 'Port', 'implements');";
        let cases = [
            (class("ts", "[]") + implements, true),
            (class("js", "[\"@Controller(\\\"items\\\")\"]"), true),
            (class("ts", "[\"@Controller\"]"), true),
            (class("ts", "[\"abstract\"]"), true),
            (class("ts", "[\"@ControllerAdvice()\"]"), false),
            (class("ts", "[\"@Injectable()\"]"), false),
            (class("py", "[\"abstract\"]") + implements, false),
        ];
        for (rows, noted) in cases {
            let conn = older_store(&rows);
            let note = older_index_note(&conn);
            let expected = noted.then_some(
                "This index has no routes or inferred links. Run `cairn index` to add them.",
            );
            assert_eq!(note, expected, "{rows}");
            assert!(
                inferred_callers(&conn, &ids(&["s"]))
                    .expect("callers")
                    .is_empty()
            );
            assert!(inferred_callees(&conn, "s").expect("callees").is_empty());
            assert!(stored_routes(&conn).expect("routes").is_empty());

            cairn_store::schema::create_type_links(&conn).expect("type links");
            assert_eq!(older_index_note(&conn), None, "new index: {rows}");
        }
    }

    #[test]
    fn web_code_is_recognized_through_the_symbol_lookup_order() {
        let conn = older_store(
            "INSERT INTO symbols (id, file_id, name, qualified_name, kind) VALUES
                 ('a', 'ts', 'save', 'service.Orders.save', 'method'),
                 ('b', 'py', 'save', 'tool.save', 'function'),
                 ('c', 'py', 'load', 'tool.load', 'function'),
                 ('d', 'js', 'loadAll', 'legacy.loadAll', 'function');",
        );
        for (name, web) in [
            ("save", true),
            ("service.Orders.save", true),
            ("tool.save", false),
            ("load", false),
            ("adAl", true),
            ("missing", false),
        ] {
            assert_eq!(concerns_web_code(&conn, &ids(&[name])), web, "{name}");
        }
        assert!(concerns_web_code(&conn, &ids(&["load", "loadAll"])));
    }
}
