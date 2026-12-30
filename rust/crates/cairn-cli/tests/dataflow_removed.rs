//! No dataflow index is made, read or carried.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use common::{DocFixture, run_cairn, without_folder};
use rusqlite::Connection;
use serde_json::Value;

type Tables = BTreeMap<String, Vec<String>>;

/// Not JSON, so a reader of the rows would fail or print it.
const UNREAD: &str = "unread-row";

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/removals")
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("folder");
    for item in std::fs::read_dir(from).expect("source folder") {
        let item = item.expect("folder item");
        let target = to.join(item.file_name());
        if item.path().is_dir() {
            copy_tree(&item.path(), &target);
        } else {
            std::fs::copy(item.path(), target).expect("copy");
        }
    }
}

/// The tables of the recorded Baseline store, with their columns.
fn recorded_tables() -> Tables {
    let text = std::fs::read_to_string(fixture().join("answers/tables.json")).expect("recording");
    let recorded: Value = serde_json::from_str(&text).expect("recorded JSON");
    serde_json::from_value(recorded["tables"].clone()).expect("tables")
}

fn tables(db: &Path) -> Tables {
    let conn = Connection::open(db).expect("open store");
    let mut statement = conn
        .prepare(
            "SELECT m.name, p.name || ' ' || p.type FROM sqlite_master m, \
             pragma_table_info(m.name) p WHERE m.type = 'table' ORDER BY m.name, p.cid",
        )
        .expect("prepare");
    let columns = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("query");
    let mut tables = Tables::new();
    for column in columns {
        let (table, column): (String, String) = column.expect("column");
        tables.entry(table).or_default().push(column);
    }
    tables
}

fn count(db: &Path, sql: &str) -> i64 {
    let conn = Connection::open(db).expect("open store");
    conn.query_row(sql, [], |row| row.get(0)).expect("count")
}

fn flags(db: &Path) -> i64 {
    count(
        db,
        "SELECT COUNT(*) FROM closure_state WHERE key IN ('dataflow_stale', 'dataflow_truncated')",
    )
}

fn unread_rows(db: &Path) -> i64 {
    count(
        db,
        &format!(
            "SELECT COUNT(*) FROM dataflow WHERE within_repo = '{UNREAD}' AND cross_repo = '{UNREAD}'"
        ),
    )
}

/// A copy of the recorded project as the workspace `name`, with its own knowledge folder.
struct Project<'a> {
    fx: &'a DocFixture,
    root: PathBuf,
    db: PathBuf,
    limit: Option<&'a str>,
}

impl<'a> Project<'a> {
    fn new(fx: &'a DocFixture, name: &str, limit: Option<&'a str>) -> Project<'a> {
        let root = fx.ws.join(name);
        copy_tree(&fixture().join("project"), &root.join("repo"));
        std::fs::create_dir_all(root.join("repo/.git")).expect("repository marker");
        let db = root.join("store.kg");
        Project {
            fx,
            root,
            db,
            limit,
        }
    }

    /// The output of a command that succeeds, without what differs between two runs.
    fn run(&self, args: &[&str]) -> String {
        let knowledge = self.root.join(".knowledge").display().to_string();
        let mut env = vec![("CAIRN_KNOWLEDGE", knowledge.as_str())];
        env.extend(
            self.limit
                .map(|limit| ("CAIRN_DATAFLOW_MAX_SYMBOLS", limit)),
        );
        let db = self.db.display().to_string();
        let mut all = args.to_vec();
        all.extend(["--db", &db]);
        let run = run_cairn(&self.fx.home, Some(&self.root), &env, &all, None);
        assert!(run.ok(), "{args:?}: {}", run.report());
        let mut text = format!("{args:?}\n{}\n{}", run.stdout, run.stderr);
        // The heading wraps the workspace path at a width that depends on the path.
        if let Some((head, rest)) = text.split_once("◆ Workspace — ")
            && let Some((_, tail)) = rest.split_once("\n│")
        {
            text = format!("{head}{tail}");
        }
        settled(&without_folder(&text, &self.fx.home.display().to_string()))
    }

    fn index(&self) -> String {
        let root = self.root.display().to_string();
        self.run(&["index", "--workspace", &root])
    }

    fn sync(&self) -> String {
        let root = self.root.display().to_string();
        self.run(&["sync", "--workspace", &root])
    }
}

/// Numbers with a decimal point are times.
fn settled(text: &str) -> String {
    let words = text.split(' ').map(|word| {
        let digits = word.trim_matches(|c: char| !c.is_ascii_digit());
        match digits.contains('.') && digits.parse::<f64>().is_ok() {
            true => word.replace(digits, "_"),
            false => word.to_string(),
        }
    });
    words.collect::<Vec<_>>().join(" ")
}

/// Index a new project, then sync, query and fully index an older store; returns every output.
fn scenario(limit: Option<&str>) -> String {
    let fx = DocFixture::new("dataflow-removed");
    // A registered daemon on a closed port, so that no command probes a running one.
    fx.write_ws(
        "../Library/LaunchAgents/dev.cairn.mcp.plist",
        b"<plist><dict><key>ProgramArguments</key><array><string>cairn</string>\
          <string>serve</string><string>run</string><string>--port</string><string>1</string>\
          </array></dict></plist>",
    );
    let recorded = recorded_tables();
    let mut without_dataflow = recorded.clone();
    without_dataflow
        .remove("dataflow")
        .expect("the Baseline has the table");

    let new = Project::new(&fx, "new", limit);
    let mut output = new.index();
    assert_eq!(tables(&new.db), without_dataflow, "a new store");
    assert_eq!(flags(&new.db), 0, "a new store");

    let old = Project::new(&fx, "old", limit);
    std::fs::copy(fixture().join("baseline.kg"), &old.db).expect("older store");
    Connection::open(&old.db)
        .expect("open store")
        .execute_batch(&format!(
            "UPDATE dataflow SET within_repo = '{UNREAD}', cross_repo = '{UNREAD}',
                 analysis_errors = '{UNREAD}';
             DELETE FROM closure_state WHERE key IN ('dataflow_stale', 'dataflow_truncated');"
        ))
        .expect("older store");
    let rows = unread_rows(&old.db);
    assert!(rows > 0, "the older store holds rows");
    let payments = old.root.join("repo/shop/payments.py");
    let mut source = std::fs::read_to_string(&payments).expect("source");
    source.push_str("\n\ndef void_payment(payment):\n    return refund_card(payment)\n");
    std::fs::write(&payments, source).expect("changed source");

    output += &old.sync();
    for args in [
        ["callers", "refund_card"],
        ["impact", "refund_card"],
        ["impact", "resolve"],
    ] {
        output += &old.run(&args);
    }
    assert!(
        output.contains("void_payment"),
        "the change was picked up: {output}"
    );
    assert!(!output.contains(UNREAD), "{output}");
    assert_eq!(tables(&old.db), recorded, "a synced older store");
    assert_eq!(unread_rows(&old.db), rows, "a synced older store");
    assert_eq!(flags(&old.db), 0, "a synced older store");

    output += &old.index();
    assert_eq!(
        tables(&old.db),
        without_dataflow,
        "a fully indexed older store"
    );
    assert_eq!(flags(&old.db), 0, "a fully indexed older store");
    assert!(!output.contains(UNREAD), "{output}");
    output
}

#[test]
fn no_dataflow_index_is_made_read_or_carried() {
    assert_eq!(scenario(Some("1")), scenario(None));
}
