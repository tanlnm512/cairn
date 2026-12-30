//! Calls whose receiver has a declared type resolve by that type; every other link stays.

mod common;

use std::path::{Path, PathBuf};

use common::{Fixture, cairn};
use rusqlite::Connection;

const STORES: &str = "\
export class ConstructorStore { save(): void {} }
export class FieldStore { save(): void {} }
export class ParameterStore { save(): void {} }
export class VariableStore { save(): void {} }
export class NewStore { save(): void {} }
export class NullableStore { save(): void {} }
export class OptionalStore { save(): void {} }
export class OriginalStore { save(): void {} }
export class RootStore { save(): void {} }
export class ParentStore extends RootStore { save(): void {} }
export class ChildStore extends ParentStore {}
";

const TYPED_CALLS: &str = "\
import {
  ChildStore, ConstructorStore, FieldStore, NewStore, NullableStore, OptionalStore,
  OriginalStore as RenamedStore, ParameterStore, VariableStore,
} from './stores';

class LocalStore { save(): void {} }

export class Jobs {
  private readonly field: FieldStore;
  constructor(private readonly injected: ConstructorStore) {}
  save(): void {}
  viaConstructor() { this.injected.save(); }
  viaField() { this.field.save(); }
  viaParameter(store: ParameterStore) { store.save(); }
  viaVariable() { const store: VariableStore = pick(); store.save(); }
  viaNew() { const store = new NewStore(); store.save(); }
  viaNullable(store: NullableStore | null) { store?.save(); }
  viaOptional(store?: OptionalStore) { store?.save(); }
  viaRenamed(store: RenamedStore) { store.save(); }
  viaSameFile(store: LocalStore) { store.save(); }
  viaInherited(store: ChildStore) { store.save(); }
}
";

const UNKNOWN_CALLS: &str = "\
import { HttpService } from '@nestjs/axios';
import { Parcel } from 'parcel-library';
import { Box } from './box';
import { Repo } from './repo';
import { Ticket } from './tickets';

export class Desk {
  viaLibrary(http: HttpService) { http.archive(); }
  viaBuiltIn(entries: Map<string, string>) { entries.archive(); }
  viaArray(boxes: Box[]) { boxes.archive(); }
  viaClassWithout(box: Box) { box.archive(); }
  viaSharedName(ticket: Ticket) { ticket.archive(); }
  viaOutsideName(parcel: Parcel) { parcel.archive(); }
  viaGeneric(repo: Repo<string>) { repo.archive(); }
}
";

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

/// An unbuilt project whose repository holds only the files that `fill` writes.
fn project(tag: &str, fill: impl FnOnce(&Path)) -> Fixture {
    let project = Fixture::new(tag);
    std::fs::remove_file(project.repo.join("mod.py")).expect("drop the default source");
    fill(&project.repo);
    project
}

fn write_files(repo: &Path, files: &[(&str, &str)]) {
    for (path, source) in files {
        let path = repo.join(path);
        std::fs::create_dir_all(path.parent().expect("folder")).expect("folder");
        std::fs::write(path, source).expect("source");
    }
}

fn callers(project: &Fixture, symbol: &str) -> String {
    let args = ["callers", symbol, "--db", &project.db];
    let (ok, out) = cairn(&project.home, Some(&project.ws), None, &args);
    assert!(ok, "callers {symbol}: {out}");
    out
}

/// `caller -> target (label)` for every call of `member`, in source order.
fn calls_of(project: &Fixture, member: &str) -> Vec<String> {
    let conn = Connection::open(&project.db).expect("open store");
    let mut stmt = conn
        .prepare(
            "SELECT s.name, COALESCE(t.qualified_name, 'nothing'), e.resolution
             FROM edges e JOIN symbols s ON s.id = e.source_id
             LEFT JOIN symbols t ON t.id = e.target_id
             WHERE e.kind = 'calls' AND e.ref_name = ?1 ORDER BY e.line, e.column, t.id",
        )
        .expect("prepare");
    stmt.query_map([member], |row| {
        let (caller, target, label): (String, String, String) =
            (row.get(0)?, row.get(1)?, row.get(2)?);
        Ok(format!("{caller} -> {target} ({label})"))
    })
    .expect("query")
    .collect::<rusqlite::Result<_>>()
    .expect("calls")
}

#[test]
fn links_outside_typed_receivers_match_recorded_baseline() {
    let project = project("typed-baseline", |repo| {
        copy_dir(&fixture("nestjs-baseline/links/project"), repo);
    });
    project.build();

    let query =
        std::fs::read_to_string(fixture("nestjs-baseline/links/links.sql")).expect("links query");
    let conn = Connection::open(&project.db).expect("open store");
    let mut stmt = conn.prepare(&query).expect("prepare");
    let columns = stmt.column_count();
    let links: Vec<String> = stmt
        .query_map([], |row| {
            let cells: Vec<String> = (0..columns)
                .map(|i| {
                    Ok(match row.get(i)? {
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
        .expect("links");

    let recorded = std::fs::read_to_string(fixture("nestjs-baseline/links/links.tsv"))
        .expect("recorded links");
    assert_eq!(links, recorded.lines().collect::<Vec<_>>());
}

#[test]
fn controller_call_reaches_injected_service_not_itself() {
    let project = project("typed-controller", |repo| {
        copy_dir(&fixture("nestjs-shop"), repo);
    });
    project.build();

    let call = "src/items/items.controller.ts:11  method findAll  (repo)  [calls exact]";
    let service = callers(&project, "items.service.ItemsService.findAll");
    assert!(service.contains(call), "{service}");
    let controller = callers(&project, "items.controller.ItemsController.findAll");
    assert!(controller.contains("class ItemsController"), "{controller}");
    assert!(!controller.contains("method findAll"), "{controller}");
}

#[test]
fn each_declared_type_source_gives_one_exact_link() {
    let project = project("typed-sources", |repo| {
        write_files(repo, &[("stores.ts", STORES), ("jobs.ts", TYPED_CALLS)]);
    });
    project.build();
    assert_eq!(
        calls_of(&project, "save"),
        [
            "viaConstructor -> stores.ConstructorStore.save (exact)",
            "viaField -> stores.FieldStore.save (exact)",
            "viaParameter -> stores.ParameterStore.save (exact)",
            "viaVariable -> stores.VariableStore.save (exact)",
            "viaNew -> stores.NewStore.save (exact)",
            "viaNullable -> stores.NullableStore.save (exact)",
            "viaOptional -> stores.OptionalStore.save (exact)",
            "viaRenamed -> stores.OriginalStore.save (exact)",
            "viaSameFile -> jobs.LocalStore.save (exact)",
            "viaInherited -> stores.ParentStore.save (exact)",
        ]
    );
}

#[test]
fn known_type_without_indexed_method_is_unresolved() {
    let project = project("typed-unknown", |repo| {
        let archive = |class: &str| format!("export class {class} {{ archive(): void {{}} }}\n");
        write_files(
            repo,
            &[
                ("desk.ts", UNKNOWN_CALLS),
                ("shelf.ts", &archive("Shelf")),
                ("parcel.ts", &archive("Parcel")),
                ("box.ts", "export class Box { open(): void {} }\n"),
                ("tickets/index.ts", "export { Ticket } from './paper';\n"),
                ("tickets/paper.ts", &archive("Ticket")),
                ("tickets/mobile.ts", &archive("Ticket")),
                (
                    "repo.ts",
                    "export interface Repo<T> { archive(): T; }\n\
                     export class FileRepo implements Repo<string> { archive() { return ''; } }\n",
                ),
            ],
        );
    });
    project.build();

    let callers_in_desk = [
        "viaLibrary",
        "viaBuiltIn",
        "viaArray",
        "viaClassWithout",
        "viaSharedName",
        "viaOutsideName",
        "viaGeneric",
    ];
    let precise = callers(&project, "archive");
    assert!(precise.contains("class Shelf"), "{precise}");
    for caller in callers_in_desk {
        assert!(!precise.contains(caller), "{precise}");
    }
    assert_eq!(
        calls_of(&project, "archive"),
        callers_in_desk.map(|caller| format!("{caller} -> nothing (unresolved)"))
    );
    let inferred: i64 = Connection::open(&project.db)
        .expect("open store")
        .query_row("SELECT COUNT(*) FROM inferred_links", [], |row| row.get(0))
        .expect("count");
    assert_eq!(inferred, 0);

    // Name matches show only when nothing is precise, and each class contains its `archive`.
    Connection::open(&project.db)
        .expect("open store")
        .execute("DELETE FROM edges WHERE kind = 'contains'", [])
        .expect("drop containers");
    let name_matches = callers(&project, "archive");
    for caller in callers_in_desk {
        assert!(
            name_matches.contains(caller),
            "{caller} is missing: {name_matches}"
        );
    }
}
