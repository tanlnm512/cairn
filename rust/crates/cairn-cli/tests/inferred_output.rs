//! `cairn callers` and `cairn impact` show inferred links in a section after the precise rows.

mod common;

use common::{Fixture, Run, run_cairn};
use rusqlite::Connection;
use serde_json::{Value, json};

const CONTRACTS: &str = "export interface OrderRepo { save(): void; }\n";
const SQL_REPO: &str = "import { OrderRepo } from './contracts';\n\
    export class SqlRepo implements OrderRepo {\n\
    \x20 save(): void {}\n\
    \x20 purge(): void {}\n\
    }\n";

/// A built project with the given TypeScript files.
fn built(tag: &str, files: &[(&str, &str)]) -> Fixture {
    let project = Fixture::new(tag);
    for (path, source) in files {
        std::fs::write(project.repo.join(path), source).expect("source");
    }
    project.build();
    project
}

/// A class whose methods `call001`, `call002`, ... stand on the lines from 4 on and each call
/// `member` through `interface`.
fn callers_through(interface: &str, member: &str, count: usize) -> String {
    let methods: String = (1..=count)
        .map(|n| format!("  call{n:03}() {{ this.dep.{member}(); }}\n"))
        .collect();
    format!(
        "import {{ {interface} }} from './contracts';\n\
         export class Service {{\n\
         \x20 constructor(private readonly dep: {interface}) {{}}\n\
         {methods}}}\n"
    )
}

fn ask(project: &Fixture, args: &[&str]) -> Run {
    let mut all = args.to_vec();
    all.extend_from_slice(&["--no-refresh", "--db", &project.db]);
    run_cairn(
        &project.home,
        Some(&project.ws),
        &[] as &[(&str, &str)],
        &all,
        None,
    )
}

fn ask_json(project: &Fixture, args: &[&str]) -> Value {
    let run = ask(project, &[args, &["--json"]].concat());
    assert!(run.ok(), "{}", run.report());
    serde_json::from_str(&run.stdout).unwrap_or_else(|e| panic!("json ({e}): {}", run.report()))
}

/// The precise text and the Inferred section of an answer that has both.
fn split_section(run: &Run) -> (&str, &str) {
    let at = run
        .stdout
        .find("Inferred (")
        .unwrap_or_else(|| panic!("no section: {}", run.report()));
    run.stdout.split_at(at)
}

fn keys(value: &Value) -> Vec<&str> {
    value
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect()
}

#[test]
fn callers_shows_inferred_section_cut_at_twenty() {
    let direct = "import { SqlRepo } from './sql';\n\
        export class Direct {\n\
        \x20 constructor(private readonly sql: SqlRepo) {}\n\
        \x20 run() { this.sql.save(); }\n\
        }\n";
    let twenty = built(
        "output-twenty",
        &[
            ("contracts.ts", CONTRACTS),
            ("sql.ts", SQL_REPO),
            ("direct.ts", direct),
            ("service.ts", &callers_through("OrderRepo", "save", 20)),
        ],
    );
    let whole = ask(&twenty, &["callers", "sql.SqlRepo.save"]);
    assert!(whole.ok(), "{}", whole.report());
    let mut expected = "direct.ts:4  method run  (repo)  [calls exact]\n\
        sql.ts:3  class SqlRepo  (repo)  [contains exact]\n\
        \n\
        Inferred (20), calls through an interface or abstract class:\n"
        .to_string();
    for n in 1..=20 {
        expected.push_str(&format!(
            "  service.ts:{}  method call{n:03}  (repo)  -> SqlRepo.save\n\
             \x20     via OrderRepo, implemented by SqlRepo\n",
            n + 3
        ));
    }
    assert_eq!(whole.stdout, expected);

    let many = built(
        "output-many",
        &[
            ("contracts.ts", "export interface Sink { flush(): void; }\n"),
            (
                "fake.spec.ts",
                "import { Sink } from './contracts';\n\
                 export class AFakeSink implements Sink { flush(): void {} }\n",
            ),
            (
                "file.ts",
                "import { Sink } from './contracts';\n\
                 export class FileSink implements Sink { flush(): void {} }\n",
            ),
            ("service.ts", &callers_through("Sink", "flush", 17)),
        ],
    );
    let cut = ask(&many, &["callers", "flush"]);
    assert!(cut.ok(), "{}", cut.report());
    let (_, section) = split_section(&cut);
    let lines: Vec<&str> = section.lines().collect();
    assert_eq!(
        lines[0],
        "Inferred (34), calls through an interface or abstract class:"
    );
    assert_eq!(lines.last(), Some(&"  ... and 14 more (34 in total)"));
    let rows: Vec<&&str> = lines.iter().filter(|l| l.contains(" -> ")).collect();
    assert_eq!(rows.len(), 20);
    assert!(rows[..17].iter().all(|r| r.ends_with("-> FileSink.flush")));
    assert!(
        rows[17..]
            .iter()
            .all(|r| r.ends_with("-> AFakeSink.flush  [test]"))
    );
}

#[test]
fn only_inferred_callers_exit_zero_with_section() {
    let project = built(
        "output-only-inferred",
        &[
            ("contracts.ts", CONTRACTS),
            ("sql.ts", SQL_REPO),
            ("service.ts", &callers_through("OrderRepo", "save", 1)),
        ],
    );
    let impact_section = "Inferred (1), reached through an interface or abstract class:\n\
        \x20 depth 0  call001  service.ts:4  (repo)\n\
        \x20     via OrderRepo, implemented by SqlRepo\n";
    let callers_section = "Inferred (1), calls through an interface or abstract class:\n\
        \x20 service.ts:4  method call001  (repo)  -> SqlRepo.save\n\
        \x20     via OrderRepo, implemented by SqlRepo\n";

    let impact = ask(&project, &["impact", "sql.SqlRepo.save"]);
    assert!(impact.ok(), "{}", impact.report());
    assert_eq!(
        impact.stdout,
        format!("Total impacted: 0\n\n{impact_section}")
    );
    let callers = ask(&project, &["callers", "sql.SqlRepo.save"]);
    assert!(callers.ok(), "{}", callers.report());
    assert_eq!(
        callers.stdout,
        format!("sql.ts:3  class SqlRepo  (repo)  [contains exact]\n\n{callers_section}")
    );

    for mode in ["--strict", "--fuzzy"] {
        let impact = ask(&project, &["impact", "sql.SqlRepo.save", mode]);
        assert!(impact.ok(), "{mode}: {}", impact.report());
        assert_eq!(split_section(&impact).1, impact_section, "{mode}");
        let callers = ask(&project, &["callers", "sql.SqlRepo.save", mode]);
        assert!(callers.ok(), "{mode}: {}", callers.report());
        assert_eq!(split_section(&callers).1, callers_section, "{mode}");

        let unused = ask(&project, &["impact", "sql.SqlRepo.purge", mode]);
        assert_eq!(unused.code, Some(1), "{mode}: {}", unused.report());
    }

    let unused = ask(&project, &["impact", "sql.SqlRepo.purge"]);
    assert_eq!(unused.code, Some(1), "{}", unused.report());
    assert_eq!(unused.stdout, "");
    assert_eq!(
        unused.stderr,
        "No impacted symbols for 'sql.SqlRepo.purge'.\n"
    );

    let mixed = built(
        "output-name-and-interface",
        &[
            ("contracts.ts", CONTRACTS),
            ("sql.ts", SQL_REPO),
            (
                "mixed.ts",
                "import { OrderRepo } from './contracts';\n\
                 export class Mixed {\n\
                 \x20 constructor(private readonly repo: OrderRepo) {}\n\
                 \x20 both(loose: any) { this.repo.save(); loose.save(); }\n\
                 }\n",
            ),
        ],
    );
    let normal = ask(&mixed, &["impact", "sql.SqlRepo.save"]);
    assert!(normal.ok(), "{}", normal.report());
    assert_eq!(
        normal.stdout,
        format!(
            "Total impacted: 1\n\nDepth 0 (1):\n  {:<30} mixed.ts  (repo)\n",
            "both"
        )
    );
    let strict = ask(&mixed, &["impact", "sql.SqlRepo.save", "--strict"]);
    assert!(strict.ok(), "{}", strict.report());
    assert_eq!(
        strict.stdout,
        "Total impacted: 0\n\n\
         Inferred (1), reached through an interface or abstract class:\n\
         \x20 depth 0  both  mixed.ts:4  (repo)\n\
         \x20     via OrderRepo, implemented by SqlRepo\n"
    );

    Connection::open(&project.db)
        .expect("open store")
        .execute("DELETE FROM edges WHERE kind = 'contains'", [])
        .expect("drop containers");
    let bare = ask(&project, &["callers", "sql.SqlRepo.save"]);
    assert!(bare.ok(), "{}", bare.report());
    assert_eq!(bare.stderr, "No precise callers for 'sql.SqlRepo.save'.\n");
    assert!(
        bare.stdout.starts_with("Inferred (1), "),
        "{}",
        bare.report()
    );
}

#[test]
fn json_marks_all_inferred_rows() {
    let project = built(
        "output-json",
        &[
            ("contracts.ts", CONTRACTS),
            ("sql.ts", SQL_REPO),
            (
                "direct.ts",
                "import { SqlRepo } from './sql';\n\
                 export class Direct {\n\
                 \x20 constructor(private readonly sql: SqlRepo) {}\n\
                 \x20 run() { this.sql.save(); this.sql.purge(); }\n\
                 }\n",
            ),
            ("service.ts", &callers_through("OrderRepo", "save", 34)),
        ],
    );
    let precise_keys = [
        "edge_line",
        "edge_column",
        "edge_kind",
        "caller_name",
        "caller_kind",
        "caller_id",
        "file_path",
        "repo",
        "resolution",
    ];

    let callers = ask_json(&project, &["callers", "sql.SqlRepo.save"]);
    let callers = callers.as_array().expect("one list");
    let (precise, inferred) = callers.split_at(2);
    assert_eq!(inferred.len(), 34);
    for row in precise {
        assert_eq!(keys(row), precise_keys);
        assert_eq!(row["resolution"], "exact");
    }
    for (row, line) in inferred.iter().zip(4..) {
        assert_eq!(row["edge_line"], line);
        assert_eq!(row["file_path"], "service.ts");
        assert_eq!(row["resolution"], "inferred");
        assert_eq!(row["target"], "SqlRepo.save");
        assert_eq!(row["reason"], "via OrderRepo, implemented by SqlRepo");
    }

    let impact = ask_json(&project, &["impact", "sql.SqlRepo.save"]);
    assert_eq!(impact["total"], 1, "the total counts precise symbols only");
    assert_eq!(impact["inferred"]["total"], 34);
    assert_eq!(impact["inferred"]["truncated"], false);
    let rows = impact["inferred"]["rows"].as_array().expect("rows");
    assert_eq!(rows.len(), 34);
    assert_eq!(
        rows[33],
        json!({
            "symbol": "call034",
            "file": "service.ts",
            "line": 37,
            "repo": "repo",
            "depth": 0,
            "target": "SqlRepo.save",
            "reason": "via OrderRepo, implemented by SqlRepo",
        })
    );

    let callers = ask_json(&project, &["callers", "sql.SqlRepo.purge"]);
    let callers = callers.as_array().expect("one list");
    assert_eq!(callers.len(), 2);
    for row in callers {
        assert_eq!(keys(row), precise_keys);
        assert_eq!(row["resolution"], "exact");
    }
    assert_eq!(
        ask_json(&project, &["impact", "sql.SqlRepo.purge"]),
        json!({
            "impacted": [{"symbol": "run", "file": "direct.ts", "repo": "repo", "depth": 0}],
            "cycles": [],
            "total": 1,
            "truncated": false,
        })
    );
}

#[test]
fn impact_walks_past_inferred_callers_by_identity() {
    let project = built(
        "output-walk",
        &[
            (
                "contracts.ts",
                "export interface OrderRepo { save(): void; saveAll(): void; }\n",
            ),
            (
                "sql.ts",
                "import { OrderRepo } from './contracts';\n\
                 export class SqlRepo implements OrderRepo {\n\
                 \x20 save(): void {}\n\
                 \x20 saveAll(): void { this.save(); }\n\
                 }\n",
            ),
            (
                "orders.service.ts",
                "import { OrderRepo } from './contracts';\n\
                 export class OrderService {\n\
                 \x20 constructor(private readonly repo: OrderRepo) {}\n\
                 \x20 createOrder() { this.repo.save(); }\n\
                 \x20 importOrders() { this.repo.saveAll(); }\n\
                 }\n",
            ),
            (
                "orders.controller.ts",
                "import { OrderService } from './orders.service';\n\
                 export class OrdersController {\n\
                 \x20 constructor(private readonly orders: OrderService) {}\n\
                 \x20 create() { this.orders.createOrder(); }\n\
                 \x20 upload() { this.orders.importOrders(); }\n\
                 }\n",
            ),
            (
                "orders.service.spec.ts",
                "import { OrderService } from './orders.service';\n\
                 export function checksCreate(orders: OrderService) { orders.createOrder(); }\n",
            ),
            (
                "importer.ts",
                "export class Importer { createOrder() {} }\n\
                 export class ImportJob {\n\
                 \x20 constructor(private readonly importer: Importer) {}\n\
                 \x20 start() { this.importer.createOrder(); }\n\
                 }\n",
            ),
            (
                "backfill.ts",
                "import { OrderRepo } from './contracts';\n\
                 import { SqlRepo } from './sql';\n\
                 export class Backfill {\n\
                 \x20 constructor(private readonly sql: SqlRepo, private readonly repo: OrderRepo) {}\n\
                 \x20 run() { this.sql.save(); this.repo.save(); }\n\
                 }\n",
            ),
        ],
    );
    let impact = |extra: &[&str]| {
        let run = ask(&project, &[&["impact", "sql.SqlRepo.save"], extra].concat());
        assert!(run.ok(), "{}", run.report());
        run
    };
    let up_to_the_service = "\x20 depth 0  createOrder  orders.service.ts:4  (repo)\n\
        \x20     via OrderRepo, implemented by SqlRepo\n\
        \x20 depth 1  create  orders.controller.ts:4  (repo)\n\
        \x20     calls createOrder\n";
    let import_service = "\x20 depth 1  importOrders  orders.service.ts:5  (repo)\n\
        \x20     via OrderRepo, implemented by SqlRepo\n";
    let import_controller = "\x20 depth 2  upload  orders.controller.ts:5  (repo)\n\
        \x20     calls importOrders\n";

    let default = impact(&[]);
    let (precise, section) = split_section(&default);
    let precise_symbols: Vec<&str> = precise
        .lines()
        .filter(|line| line.starts_with("  "))
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    assert_eq!(precise_symbols, ["run", "saveAll"]);
    assert_eq!(
        section,
        format!(
            "Inferred (4), reached through an interface or abstract class:\n\
             \x20 Tests excluded: 1 (--include-tests lists them)\n\
             {up_to_the_service}{import_service}{import_controller}"
        )
    );
    assert_eq!(
        split_section(&impact(&["--depth", "1"])).1,
        format!(
            "Inferred (3), reached through an interface or abstract class:\n\
             \x20 Tests excluded: 1 (--include-tests lists them)\n\
             {up_to_the_service}{import_service}"
        ),
        "the walk stops at importOrders, before its controller"
    );
    assert_eq!(
        split_section(&impact(&["--include-tests"])).1,
        format!(
            "Inferred (5), reached through an interface or abstract class:\n\
             {up_to_the_service}\
             \x20 depth 1  checksCreate  orders.service.spec.ts:2  (repo)\n\
             \x20     calls createOrder\n\
             {import_service}{import_controller}"
        )
    );
}

#[test]
fn impact_over_symbol_cap_says_at_least() {
    let project = built(
        "output-cap",
        &[
            ("contracts.ts", CONTRACTS),
            ("sql.ts", SQL_REPO),
            ("service.ts", &callers_through("OrderRepo", "save", 501)),
        ],
    );
    let run = ask(&project, &["impact", "sql.SqlRepo.save"]);
    assert!(run.ok(), "{}", run.report());
    let (_, section) = split_section(&run);
    assert!(
        section.starts_with("Inferred (at least 500), "),
        "{section}"
    );
    let rows = section.lines().filter(|l| l.starts_with("  depth "));
    assert_eq!(rows.count(), 20);
}

#[test]
fn guarded_impact_keeps_the_inferred_section() {
    let project = built(
        "output-guard",
        &[
            ("contracts.ts", CONTRACTS),
            (
                "sql.ts",
                "import { OrderRepo } from './contracts';\n\
                 export class SqlRepo implements OrderRepo {\n\
                 \x20 save(): void { this.retry(); }\n\
                 \x20 retry(): void { this.save(); }\n\
                 }\n",
            ),
            ("service.ts", &callers_through("OrderRepo", "save", 1)),
        ],
    );
    let guarded = ["impact", "sql.SqlRepo.save", "--guard", "--threshold", "0"];
    let run = ask(&project, &guarded);
    assert!(run.ok(), "{}", run.report());
    let (precise, section) = split_section(&run);
    assert!(precise.starts_with("Warning: "), "{precise}");
    assert!(section.contains("depth 0  call001"), "{section}");

    let answer = ask_json(&project, &guarded);
    assert_eq!(answer["guard"]["collision"], true);
    assert_eq!(answer["inferred"]["total"], 1);
}
