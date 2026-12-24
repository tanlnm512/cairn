//! Calls on interfaces and abstract classes link to every method that may run, marked inferred.

mod common;

use std::path::Path;

use cairn_build::scip::proto;
use cairn_query::graph::inferred::inferred_callees;
use common::{Fixture, Run, run_cairn};
use prost::Message as _;
use rusqlite::Connection;

/// A built project with the given TypeScript files.
fn built(tag: &str, files: &[(&str, &str)]) -> Fixture {
    let project = Fixture::new(tag);
    write_files(&project.repo, files);
    project.build();
    project
}

fn write_files(repo: &Path, files: &[(&str, &str)]) {
    for (path, source) in files {
        let path = repo.join(path);
        std::fs::create_dir_all(path.parent().expect("folder")).expect("folder");
        std::fs::write(path, source).expect("source");
    }
}

/// `member -> method, reason` for each inferred link of a caller, `[test]` for a test one.
fn inferred(project: &Fixture, caller: &str) -> Vec<String> {
    let conn = Connection::open(&project.db).expect("open store");
    let caller_id: String = conn
        .query_row(
            "SELECT id FROM symbols WHERE qualified_name = ?1",
            [caller],
            |row| row.get(0),
        )
        .expect("caller");
    inferred_callees(&conn, &caller_id)
        .expect("inferred calls")
        .iter()
        .map(|call| {
            let mark = if call.test { " [test]" } else { "" };
            format!(
                "{} -> {}, {}{mark}",
                call.member,
                call.method,
                call.reason()
            )
        })
        .collect()
}

/// `member -> target (label, source)` for each call edge of a caller.
fn precise(project: &Fixture, caller: &str) -> Vec<String> {
    let conn = Connection::open(&project.db).expect("open store");
    let mut stmt = conn
        .prepare(
            "SELECT COALESCE(e.ref_name, 'save'), COALESCE(t.qualified_name, 'nothing'),
                    e.resolution, e.source
             FROM edges e JOIN symbols s ON s.id = e.source_id
             LEFT JOIN symbols t ON t.id = e.target_id
             WHERE e.kind = 'calls' AND s.qualified_name = ?1 ORDER BY e.line, e.column, 1",
        )
        .expect("prepare");
    stmt.query_map([caller], |row| {
        let (member, target): (String, String) = (row.get(0)?, row.get(1)?);
        let (label, source): (String, String) = (row.get(2)?, row.get(3)?);
        Ok(format!("{member} -> {target} ({label}, {source})"))
    })
    .expect("query")
    .collect::<rusqlite::Result<_>>()
    .expect("calls")
}

#[test]
fn interface_call_links_every_declared_implementation() {
    let project = built(
        "inferred-interface",
        &[
            (
                "contracts.ts",
                "export interface OrderRepo { save(): void; }\n\
                 export interface AuditedRepo extends OrderRepo { audit(): void; }\n\
                 export interface Clock { now(): number; }\n\
                 export interface Mailer { send(): void; }\n",
            ),
            (
                "sql.ts",
                "import { OrderRepo } from './contracts';\n\
                 export class SqlRepo implements OrderRepo { save(): void {} }\n",
            ),
            (
                "audited.ts",
                "import { AuditedRepo } from './contracts';\n\
                 export class LedgerRepo implements AuditedRepo { save(): void {} audit(): void {} }\n",
            ),
            (
                "cached.ts",
                "import { SqlRepo } from './sql';\n\
                 export class CachedRepo extends SqlRepo { save(): void {} }\n",
            ),
            (
                "fake.spec.ts",
                "import { OrderRepo } from './contracts';\n\
                 export class AFakeRepo implements OrderRepo { save(): void {} }\n",
            ),
            (
                "lookalike.ts",
                "export class LookalikeRepo { save(): void {} send(): void {} }\n",
            ),
            (
                "clock.ts",
                "import { Clock } from './contracts';\n\
                 export class SystemClock implements Clock { now(): number { return 0; } }\n",
            ),
            (
                "service.ts",
                "import { Clock, Mailer, OrderRepo } from './contracts';\n\
                 export class Service {\n\
                 \x20 constructor(private repo: OrderRepo, private clock: Clock, private mailer: Mailer) {}\n\
                 \x20 create() { this.repo.save(); }\n\
                 \x20 stamp() { return this.clock.now(); }\n\
                 \x20 notify() { this.mailer.send(); }\n\
                 }\n",
            ),
        ],
    );

    assert_eq!(
        inferred(&project, "service.Service.create"),
        [
            "save -> CachedRepo.save, via OrderRepo, implemented by CachedRepo",
            "save -> LedgerRepo.save, via OrderRepo, implemented by LedgerRepo",
            "save -> SqlRepo.save, via OrderRepo, implemented by SqlRepo",
            "save -> AFakeRepo.save, via OrderRepo, implemented by AFakeRepo [test]",
        ]
    );
    assert_eq!(
        inferred(&project, "service.Service.stamp"),
        ["now -> SystemClock.now, via Clock, implemented by SystemClock"]
    );
    assert_eq!(
        precise(&project, "service.Service.stamp"),
        ["now -> nothing (unresolved, tree_sitter)"],
        "one implementation is not a precise link"
    );
    assert!(inferred(&project, "service.Service.notify").is_empty());
}

#[test]
fn abstract_class_call_links_each_method_that_would_run() {
    let fake_rule = |path: &'static str, parent: &str| {
        let up = "../".repeat(path.matches('/').count());
        let module = parent.to_lowercase();
        let source = format!(
            "import {{ Rule }} from '{up}rule';\n\
             import {{ {parent} }} from '{up}{module}';\n\
             export class FakeRule extends {parent} implements Rule {{}}\n"
        );
        (path, source)
    };
    let fakes = [
        fake_rule("a/__tests__/fake.ts", "Season"),
        fake_rule("a/fake.spec.ts", "Season"),
        fake_rule("a/fake.test.ts", "Season"),
        fake_rule("a/spec/fake.ts", "Season"),
        fake_rule("a/test/fake.ts", "Season"),
        fake_rule("a/test_fake.ts", "Season"),
        fake_rule("a/tests/fake.ts", "Season"),
        fake_rule("c/fake.spec.ts", "Holiday"),
    ];
    let fakes = fakes
        .each_ref()
        .map(|(path, source)| (*path, source.as_str()));
    let project = built(
        "inferred-abstract",
        &[
            &fakes[..],
            &[
                (
                    "rule.ts",
                    "export abstract class Rule {\n\
                 \x20 abstract discount(): number;\n\
                 \x20 label(): string { return 'standard'; }\n\
                 \x20 apply(): number { return this.round(this.discount()); }\n\
                 \x20 round(amount: number): number { return amount; }\n\
                 }\n",
                ),
                (
                    "flat.ts",
                    "import { Rule } from './rule';\n\
                 export class FlatRule extends Rule {\n\
                 \x20 discount(): number { return 5; }\n\
                 \x20 label(): string { return 'flat'; }\n\
                 }\n",
                ),
                (
                    "percent.ts",
                    "import { Rule } from './rule';\n\
                 export class PercentRule extends Rule {\n\
                 \x20 discount(): number { return 1; }\n\
                 \x20 label(): string { return 'percent'; }\n\
                 }\n",
                ),
                (
                    "season.ts",
                    "export class Season { discount(): number { return 3; } }\n",
                ),
                (
                    "a/winter.ts",
                    "import { Rule } from '../rule';\n\
                 import { Season } from '../season';\n\
                 export class WinterRule extends Season implements Rule {}\n",
                ),
                (
                    "b/autumn.ts",
                    "import { Rule } from '../rule';\n\
                 import { Season } from '../season';\n\
                 export class AutumnRule extends Season implements Rule {}\n",
                ),
                (
                    "holiday.ts",
                    "export class Holiday { discount(): number { return 4; } }\n",
                ),
                (
                    "pricing.ts",
                    "import { Rule } from './rule';\n\
                 export class Pricing {\n\
                 \x20 constructor(private readonly rule: Rule) {}\n\
                 \x20 price() { return this.rule.discount(); }\n\
                 \x20 name() { return this.rule.label(); }\n\
                 }\n",
                ),
            ],
        ]
        .concat(),
    );

    let discounts = [
        "discount -> FlatRule.discount, via Rule, extended by FlatRule",
        "discount -> PercentRule.discount, via Rule, extended by PercentRule",
        "discount -> Season.discount, via Rule, extended by WinterRule, inherited from Season",
        "discount -> Holiday.discount, via Rule, extended by FakeRule, inherited from Holiday [test]",
    ];
    assert_eq!(inferred(&project, "pricing.Pricing.price"), discounts);
    assert_eq!(
        inferred(&project, "pricing.Pricing.name"),
        [
            "label -> FlatRule.label, via Rule, extended by FlatRule",
            "label -> PercentRule.label, via Rule, extended by PercentRule",
            "label -> Rule.label, via Rule, implemented by Rule",
        ]
    );
    assert_eq!(
        inferred(&project, "rule.Rule.apply"),
        discounts,
        "the abstract call on this"
    );
    let mut own_calls = precise(&project, "rule.Rule.apply");
    own_calls.sort();
    assert_eq!(
        own_calls,
        [
            "discount -> nothing (unresolved, tree_sitter)",
            "round -> rule.Rule.round (exact, tree_sitter)",
        ]
    );
}

const SAVE_SYMBOL: &str = "scip-typescript npm shop 1.0.0 src/`sql.ts`/SqlRepo#save().";

/// A SCIP document with one occurrence of `save`, where the source first has it.
fn save_in(path: &str, source: &str, roles: i32) -> proto::Document {
    let (line, text) = source
        .lines()
        .enumerate()
        .find(|(_, text)| text.contains("save()"))
        .expect("a line with save");
    let column = text.find("save()").expect("column") as i32;
    proto::Document {
        relative_path: path.to_string(),
        occurrences: vec![proto::Occurrence {
            symbol: SAVE_SYMBOL.to_string(),
            symbol_roles: roles,
            typed_range: Some(proto::occurrence::TypedRange::SingleLineRange(
                proto::SingleLineRange {
                    line: line as i32,
                    start_character: column,
                    end_character: column + 4,
                },
            )),
            ..proto::Occurrence::default()
        }],
        ..proto::Document::default()
    }
}

#[test]
fn scip_exact_call_has_no_inferred_links() {
    const DEFINITION: i32 = 1;
    let service = |class: &str| {
        format!(
            "import {{ OrderRepo }} from './order.repo';\n\
             export class {class} {{\n\
             \x20 constructor(private readonly repo: OrderRepo) {{}}\n\
             \x20 create() {{ this.repo.save(); }}\n\
             }}\n"
        )
    };
    let sql = "import { OrderRepo } from './order.repo';\n\
               export class SqlRepo implements OrderRepo { save() {} }\n";
    let covered = service("Covered");

    let project = Fixture::new("inferred-scip");
    write_files(
        &project.repo,
        &[
            (
                "order.repo.ts",
                "export interface OrderRepo { save(): void; }\n",
            ),
            ("sql.ts", sql),
            (
                "file.ts",
                "import { OrderRepo } from './order.repo';\n\
                 export class FileRepo implements OrderRepo { save() {} }\n",
            ),
            ("covered.ts", &covered),
            ("open.ts", &service("Open")),
        ],
    );
    let index = proto::Index {
        documents: vec![
            save_in("sql.ts", sql, DEFINITION),
            save_in("covered.ts", &covered, 0),
        ],
        ..proto::Index::default()
    };
    std::fs::write(project.ws.join("index.scip"), index.encode_to_vec()).expect("index");
    std::fs::write(
        project.ws.join("cairn.json"),
        r#"{"scip": {"indexes": {"typescript": "index.scip"}}}"#,
    )
    .expect("config");
    project.build();

    assert_eq!(
        precise(&project, "covered.Covered.create"),
        ["save -> sql.SqlRepo.save (exact, scip)"]
    );
    assert!(inferred(&project, "covered.Covered.create").is_empty());
    assert_eq!(
        inferred(&project, "open.Open.create"),
        [
            "save -> FileRepo.save, via OrderRepo, implemented by FileRepo",
            "save -> SqlRepo.save, via OrderRepo, implemented by SqlRepo",
        ]
    );
}

/// Runs a command on the project's workspace and the given store.
fn cairn(project: &Fixture, db: &str, command: &[&str]) -> Run {
    let ws = project.ws.to_str().expect("utf8");
    let args = [command, &["--workspace", ws, "--db", db]].concat();
    let run = run_cairn::<&str, &str>(&project.home, None, &[], &args, None);
    assert!(run.ok(), "{command:?}: {}", run.report());
    run
}

/// Every inferred link of a store by the places it joins.
fn all_inferred(db: &str) -> Vec<String> {
    let conn = Connection::open(db).expect("open store");
    let mut stmt = conn
        .prepare(
            "SELECT s.qualified_name || ':' || l.line || ' -> ' || t.qualified_name AS link
             FROM inferred_links l JOIN symbols s ON s.id = l.source_id
             JOIN symbols t ON t.id = l.target_id ORDER BY link",
        )
        .expect("prepare");
    stmt.query_map([], |row| row.get(0))
        .expect("query")
        .collect::<rusqlite::Result<_>>()
        .expect("links")
}

#[test]
fn an_index_holds_the_same_links_up_to_the_limit_after_index_and_sync() {
    const LIMIT: i64 = 200_000;
    const MISSING: &str = "Some inferred links are missing";
    let classes = |prefix: &str, count: usize| -> String {
        let class =
            |n| format!("export class {prefix}{n} implements OrderRepo {{ save() {{}} }}\n");
        let import = "import { OrderRepo } from './contracts';\n".to_string();
        import + &(0..count).map(class).collect::<String>()
    };
    let caller = |name: &str, calls: usize| {
        format!(
            "import {{ OrderRepo }} from './contracts';\n\
             export function {name}(repo: OrderRepo) {{\n{}}}\n",
            "  repo.save();\n".repeat(calls)
        )
    };
    let (sql, covered) = (classes("SqlRepo", 1), caller("covered", 1));
    let (early, first_classes) = (caller("early", 201), classes("A", 250));

    let project = Fixture::new("inferred-limit");
    write_files(
        &project.repo,
        &[
            (
                "contracts.ts",
                "export interface OrderRepo { save(): void; }\n",
            ),
            ("covered.ts", &covered),
            ("early.ts", &early),
            ("late.ts", &caller("late", 201)),
            ("repos_a.ts", &first_classes),
            ("repos_b.ts", &classes("B", 248)),
            ("sql.ts", &sql),
        ],
    );
    let assert_cut = |run: &Run, db: &str| {
        assert!(run.stderr.contains(MISSING), "{}", run.report());
        let conn = Connection::open(db).expect("open store");
        let stored: i64 = conn
            .query_row("SELECT COUNT(*) FROM inferred_links", [], |row| row.get(0))
            .expect("count");
        assert_eq!(stored, LIMIT);
    };
    assert_cut(&cairn(&project, &project.db, &["index"]), &project.db);

    // The new rows of both files follow all others, so an order by row id would cut elsewhere.
    write_files(
        &project.repo,
        &[
            ("early.ts", &format!("\n{early}")),
            ("repos_a.ts", &format!("\n{first_classes}")),
        ],
    );
    assert_cut(&cairn(&project, &project.db, &["sync"]), &project.db);
    let fresh = format!("{}.fresh", project.db);
    assert_cut(&cairn(&project, &fresh, &["build"]), &fresh);
    assert!(
        all_inferred(&project.db) == all_inferred(&fresh),
        "sync and a fresh index cut at different links"
    );
    let ws = project.ws.to_str().expect("utf8");
    let init = ["init", "--workspace", ws];
    let run = run_cairn::<&str, &str>(&project.home, None, &[], &init, None);
    assert!(run.ok() && run.stderr.contains(MISSING), "{}", run.report());
    assert!(!run.stdout.contains(MISSING), "{}", run.report());

    let index = proto::Index {
        documents: vec![
            save_in("sql.ts", &sql, 1),
            save_in("covered.ts", &covered, 0),
        ],
        ..proto::Index::default()
    };
    let index_path = project.ws.join("index.scip");
    std::fs::write(&index_path, index.encode_to_vec()).expect("index");
    let import = ["import-scip", index_path.to_str().expect("utf8")];
    assert_cut(&cairn(&project, &project.db, &import), &project.db);

    std::fs::remove_file(project.repo.join("late.ts")).expect("remove");
    let run = cairn(&project, &project.db, &["sync"]);
    assert!(!run.stderr.contains(MISSING), "{}", run.report());
}
