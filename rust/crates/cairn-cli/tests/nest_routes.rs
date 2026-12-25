//! NestJS decorators become stored routes, the same ones in every kind of build.

mod common;

use std::path::{Path, PathBuf};

use common::{Fixture, cairn};
use rusqlite::Connection;

const CONTROLLERS: &str = r#"import { All, Controller, Delete, Get, Head, Options, Patch, Post, Put } from "@nestjs/common";

const REPORTS_PATH = "reports";

@Controller("items")
export class ItemsController {
  @Get()
  list() {}

  @Post("bulk")
  create() {}

  @Put(":id/state")
  replace() {}

  @Patch(":id")
  change() {}

  @Delete(":id")
  remove() {}

  @Options("bulk")
  describe() {}

  @Head(":id")
  probe() {}

  @All("*")
  fallback() {}
}

@Controller("/archive/")
export class ArchiveController {
  @Get("//old/")
  old() {}
}

@Controller()
export class HealthController {
  @Get()
  check() {}
}

@Controller({ path: "orders", version: "2" })
export class OrdersController {
  @Get("open")
  open() {}
}

@Controller(["cats", "dogs"])
export class PetsController {
  @Get(["names", "ages"])
  facts() {}
}

@Controller(REPORTS_PATH)
export class ReportsController {
  @Get("daily")
  daily() {}
}

export class StockClient {
  @Get("stock")
  levels() {}

  @Post("stock")
  reserve() {}
}
"#;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/fixtures")
        .join(name)
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("folder");
    for entry in std::fs::read_dir(from).expect("read folder") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy file");
        }
    }
}

fn rows(db: &str, sql: &str) -> Vec<String> {
    let conn = Connection::open(db).expect("open store");
    let mut stmt = conn.prepare(sql).expect("prepare");
    let columns = stmt.column_count();
    stmt.query_map([], |row| {
        let cells: Vec<String> = (0..columns)
            .map(|i| {
                let cell: rusqlite::types::Value = row.get(i)?;
                Ok(match cell {
                    rusqlite::types::Value::Integer(n) => n.to_string(),
                    rusqlite::types::Value::Text(text) => text,
                    other => format!("{other:?}"),
                })
            })
            .collect::<rusqlite::Result<_>>()?;
        Ok(cells.join("\t"))
    })
    .expect("query")
    .collect::<rusqlite::Result<_>>()
    .expect("rows")
}

#[test]
fn decorators_give_exact_route_set() {
    let project = Fixture::new("nest-routes");
    std::fs::write(project.repo.join("controllers.ts"), CONTROLLERS).expect("source");
    project.build();

    let source: Vec<&str> = CONTROLLERS.lines().collect();
    let routes: Vec<String> = rows(
        &project.db,
        "SELECT r.line, r.method, r.path, s.qualified_name
         FROM routes r JOIN symbols s ON s.id = r.handler_id ORDER BY r.line, r.method, r.path",
    )
    .iter()
    .map(|route| {
        let (line, route) = route.split_once('\t').expect("line");
        let line: usize = line.parse().expect("line number");
        let decorated = source[line].trim().split('(').next().expect("method");
        let handler = route.rsplit('.').next().expect("handler");
        assert_eq!(decorated, handler, "line {line} is not the decorator's");
        format!("{} {}", source[line - 1].trim(), route.replace('\t', " "))
    })
    .collect();

    let expected = [
        "@Get() GET /items controllers.ItemsController.list",
        "@Post(\"bulk\") POST /items/bulk controllers.ItemsController.create",
        "@Put(\":id/state\") PUT /items/:id/state controllers.ItemsController.replace",
        "@Patch(\":id\") PATCH /items/:id controllers.ItemsController.change",
        "@Delete(\":id\") DELETE /items/:id controllers.ItemsController.remove",
        "@Options(\"bulk\") OPTIONS /items/bulk controllers.ItemsController.describe",
        "@Head(\":id\") HEAD /items/:id controllers.ItemsController.probe",
        "@All(\"*\") ALL /items/* controllers.ItemsController.fallback",
        "@Get(\"//old/\") GET /archive/old controllers.ArchiveController.old",
        "@Get() GET / controllers.HealthController.check",
        "@Get(\"open\") GET /orders/open controllers.OrdersController.open",
        "@Get([\"names\", \"ages\"]) GET /cats/ages controllers.PetsController.facts",
        "@Get([\"names\", \"ages\"]) GET /cats/names controllers.PetsController.facts",
        "@Get([\"names\", \"ages\"]) GET /dogs/ages controllers.PetsController.facts",
        "@Get([\"names\", \"ages\"]) GET /dogs/names controllers.PetsController.facts",
        "@Get(\"daily\") GET /REPORTS_PATH/daily controllers.ReportsController.daily",
    ];
    assert_eq!(routes, expected);
}

/// The shop beside a second repository that calls one of its interfaces.
fn shop_with_worker(tag: &str) -> Fixture {
    let project = Fixture::new(tag);
    copy_dir(&fixture("nestjs-shop"), &project.repo);
    let worker = project.ws.join("worker");
    std::fs::create_dir_all(worker.join(".git")).expect("repo marker");
    std::fs::write(
        worker.join("import-job.ts"),
        "import { OrderRepo } from \"../repo/src/orders/order.repo\";\n\
         import { AuditLog } from \"../repo/src/audit/audit-log\";\n\
         export class ImportJob {\n\
         \x20 constructor(private readonly repo: OrderRepo, private readonly log: AuditLog) {}\n\
         \x20 run() { this.repo.save(null); this.log.record(\"imported\"); }\n\
         }\n",
    )
    .expect("source");
    project
}

fn build(project: &Fixture, db: &str, options: &[&str]) {
    let ws = project.ws.to_str().expect("utf8 ws");
    let args = [&["build", "--workspace", ws, "--db", db], options].concat();
    let (ok, out) = cairn(&project.home, None, None, &args);
    assert!(ok, "{options:?}: {out}");
}

/// Every call, route and inferred link of a store, without row ids.
fn graph(db: &str) -> Vec<String> {
    let call_links =
        std::fs::read_to_string(fixture("nestjs-baseline/links/links.sql")).expect("links query");
    let mut graph = rows(db, &call_links);
    graph.extend(rows(
        db,
        "SELECT f.path, r.line, r.method, r.path, s.qualified_name
         FROM routes r JOIN symbols s ON s.id = r.handler_id JOIN files f ON f.id = s.file_id
         ORDER BY 1, 2, 3, 4, 5",
    ));
    graph.extend(rows(
        db,
        "SELECT sf.repo_id, sf.path, l.line, l.column, l.member, t.qualified_name, y.name, i.name
         FROM inferred_links l
         JOIN symbols s ON s.id = l.source_id JOIN files sf ON sf.id = s.file_id
         JOIN symbols t ON t.id = l.target_id JOIN symbols y ON y.id = l.type_id
         JOIN symbols i ON i.id = l.impl_id
         ORDER BY 1, 2, 3, 4, 6",
    ));
    graph
}

#[test]
fn every_kind_of_build_gives_the_same_routes_and_links() {
    let project = shop_with_worker("nest-build-kinds");
    let store = |name: &str| {
        let path = project.ws.join(name);
        path.to_str().expect("utf8 store").to_string()
    };
    let full = store("full.kg");
    build(&project, &full, &[]);
    let expected = graph(&full);
    let from_worker = "worker\timport-job.ts\t5\t";
    let worker_links: Vec<&String> = expected
        .iter()
        .filter(|row| row.starts_with(from_worker))
        .collect();
    assert_eq!(
        worker_links.len(),
        3,
        "one per implementation: {worker_links:?}"
    );

    let staged = store("staged.kg");
    build(&project, &staged, &["--staging"]);
    assert_eq!(graph(&staged), expected, "staged build");

    let by_repo = store("by-repo.kg");
    build(&project, &by_repo, &["--repo", "repo"]);
    build(&project, &by_repo, &["--repo", "worker"]);
    assert_eq!(graph(&by_repo), expected, "one repository after the other");

    build(&project, &full, &["--repo", "repo"]);
    assert_eq!(graph(&full), expected, "one repository built again");
}

#[test]
fn building_one_repository_keeps_an_older_index_old() {
    let project = shop_with_worker("nest-older-index");
    build(&project, &project.db, &[]);
    Connection::open(&project.db)
        .expect("open store")
        .execute_batch("DROP TABLE inferred_links; DROP TABLE routes; DROP TABLE type_facts;")
        .expect("make the index an older one");

    build(&project, &project.db, &["--repo", "repo"]);

    let controller_calls = "SELECT resolution_basis FROM edges e
        JOIN symbols s ON s.id = e.source_id
        WHERE e.kind = 'calls' AND s.qualified_name = 'items.controller.ItemsController.findAll'";
    assert_eq!(rows(&project.db, controller_calls), ["same_file"]);
    let new_tables = "SELECT COUNT(*) FROM sqlite_master
        WHERE name IN ('inferred_links', 'routes', 'type_facts')";
    assert_eq!(rows(&project.db, new_tables), ["0"]);
}
