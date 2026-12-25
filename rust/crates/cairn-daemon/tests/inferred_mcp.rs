// F8
//! Inferred links and the older-index note as an MCP client sees them.

mod common;

use std::path::Path;

use cairn_daemon::server::{self, DaemonConfig, ServeHandle};
use common::{McpClient, TempStore, repo_root};
use serde_json::{Value, json};

const OLDER_INDEX_NOTE: &str =
    "This index has no routes or inferred links. Run `cairn index` to add them.";

/// The order-taking part of `nestjs-shop`: `create` saves through the interface `OrderRepo`.
const SHOP_ROWS: &str = "
    INSERT INTO repos (id, name, path, language) VALUES ('shop', 'shop', '.', 'typescript');
    INSERT INTO files (id, repo_id, path, language) VALUES
        ('controller', 'shop', 'src/orders/orders.controller.ts', 'typescript'),
        ('service', 'shop', 'src/orders/orders.service.ts', 'typescript'),
        ('port', 'shop', 'src/orders/order.repo.ts', 'typescript'),
        ('sql', 'shop', 'src/orders/sql-order.repo.ts', 'typescript'),
        ('file', 'shop', 'src/orders/file-order.repo.ts', 'typescript'),
        ('spec', 'shop', 'src/orders/orders.service.spec.ts', 'typescript'),
        ('audit', 'shop', 'src/audit/audit-log.ts', 'typescript');
    INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end) VALUES
        ('Controller', 'controller', 'OrdersController', 'orders.controller.OrdersController', 'class', 6, 18),
        ('Controller.create', 'controller', 'create', 'orders.controller.OrdersController.create', 'method', 10, 12),
        ('Service', 'service', 'OrdersService', 'orders.service.OrdersService', 'class', 8, 25),
        ('Service.create', 'service', 'create', 'orders.service.OrdersService.create', 'method', 15, 20),
        ('OrderRepo', 'port', 'OrderRepo', 'order.repo.OrderRepo', 'interface', 5, 8),
        ('toRow', 'sql', 'toRow', 'sql-order.repo.toRow', 'function', 6, 8),
        ('Sql', 'sql', 'SqlOrderRepo', 'sql-order.repo.SqlOrderRepo', 'class', 11, 22),
        ('Sql.save', 'sql', 'save', 'sql-order.repo.SqlOrderRepo.save', 'method', 14, 16),
        ('File', 'file', 'FileOrderRepo', 'file-order.repo.FileOrderRepo', 'class', 7, 19),
        ('File.save', 'file', 'save', 'file-order.repo.FileOrderRepo.save', 'method', 10, 12),
        ('Fake', 'spec', 'InMemoryOrderRepo', 'orders.service.spec.InMemoryOrderRepo', 'class', 9, 19),
        ('Fake.save', 'spec', 'save', 'orders.service.spec.InMemoryOrderRepo.save', 'method', 12, 14),
        ('AuditLog.record', 'audit', 'record', 'audit-log.AuditLog.record', 'method', 6, 8);
    INSERT INTO edges (id, source_id, target_id, target_name, ref_name, kind, line, resolution) VALUES
        ('c1', 'Controller', 'Controller.create', 'create', NULL, 'contains', 10, 'exact'),
        ('c2', 'Service', 'Service.create', 'create', NULL, 'contains', 15, 'exact'),
        ('c3', 'Sql', 'Sql.save', 'save', NULL, 'contains', 14, 'exact'),
        ('c4', 'File', 'File.save', 'save', NULL, 'contains', 10, 'exact'),
        ('c5', 'Fake', 'Fake.save', 'save', NULL, 'contains', 12, 'exact'),
        ('i1', 'Sql', 'OrderRepo', NULL, 'OrderRepo', 'implements', 11, 'exact'),
        ('i2', 'File', 'OrderRepo', NULL, 'OrderRepo', 'implements', 7, 'exact'),
        ('i3', 'Fake', 'OrderRepo', NULL, 'OrderRepo', 'implements', 9, 'exact'),
        ('e1', 'Controller.create', 'Service.create', NULL, 'create', 'calls', 11, 'exact'),
        ('e2', 'Service.create', NULL, 'save', 'save', 'calls', 17, 'unresolved'),
        ('e3', 'Service.create', 'AuditLog.record', NULL, 'record', 'calls', 18, 'exact'),
        ('e4', 'Sql.save', 'toRow', NULL, 'toRow', 'calls', 15, 'exact');
    INSERT INTO routes (handler_id, method, path, line) VALUES
        ('Controller.create', 'POST', '/orders/bulk', 9);
    INSERT INTO inferred_links (source_id, line, column, member, target_id, type_id, impl_id) VALUES
        ('Service.create', 17, 20, 'save', 'Sql.save', 'OrderRepo', 'Sql'),
        ('Service.create', 17, 20, 'save', 'File.save', 'OrderRepo', 'File'),
        ('Service.create', 17, 20, 'save', 'Fake.save', 'OrderRepo', 'Fake');";

fn indexed_shop(tag: &str) -> TempStore {
    let shop = TempStore::from_fixture(&repo_root().join("tests/fixtures/nestjs-shop"), tag, &[]);
    let conn = cairn_store::schema::open_initialized(&shop.0.join("store.kg")).expect("store");
    cairn_store::schema::create_type_links(&conn).expect("type links");
    conn.execute_batch(SHOP_ROWS).expect("shop rows");
    shop
}

struct Agent {
    client: McpClient,
    server: ServeHandle,
}

impl Agent {
    async fn connect(db: &Path, workspace: &Path, read_only: bool) -> Self {
        let mut config = DaemonConfig::for_store(db.to_path_buf());
        config.workspace = workspace.to_path_buf();
        config.api_key = None;
        config.read_only = read_only;
        let (addr, server) = server::serve_config(config, "127.0.0.1:0".parse().unwrap())
            .await
            .expect("serve");
        let mut client = McpClient::connect(addr).expect("connect");
        client.initialize();
        Self { client, server }
    }

    fn ask(&mut self, tool: &str, args: Value) -> String {
        let message = self.client.call_tool(tool, args);
        let result = &message["result"];
        assert_ne!(result["isError"], true, "{tool}: {message}");
        result["structuredContent"]["result"]
            .as_str()
            .unwrap_or_else(|| panic!("{tool}: {message}"))
            .to_string()
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        self.server.stop();
    }
}

/// The parts of `answer` before and from its only Inferred heading.
fn split_at_inferred<'a>(answer: &'a str, heading: &str) -> (&'a str, &'a str) {
    assert_eq!(answer.matches("Inferred (").count(), 1, "{answer}");
    let at = answer
        .find(heading)
        .unwrap_or_else(|| panic!("{heading} in {answer}"));
    answer.split_at(at)
}

#[tokio::test(flavor = "multi_thread")]
async fn callers_impact_and_explore_show_inferred_section() {
    let shop = indexed_shop("inferred-section");
    let mut agent = Agent::connect(&shop.0.join("store.kg"), &shop.0, false).await;

    for compact in [false, true] {
        let callers = agent.ask("get_callers", json!({"name": "save", "compact": compact}));
        let (precise, inferred) = split_at_inferred(&callers, "Inferred (3)");
        assert!(precise.contains("SqlOrderRepo"), "{callers}");
        assert_eq!(
            inferred,
            "Inferred (3), calls through an interface or abstract class:
  src/orders/orders.service.ts:17  method create  (shop)  -> FileOrderRepo.save
      via OrderRepo, implemented by FileOrderRepo
  src/orders/orders.service.ts:17  method create  (shop)  -> SqlOrderRepo.save
      via OrderRepo, implemented by SqlOrderRepo
  src/orders/orders.service.ts:17  method create  (shop)  -> InMemoryOrderRepo.save  [test]
      via OrderRepo, implemented by InMemoryOrderRepo"
        );
    }

    let sql_save = "sql-order.repo.SqlOrderRepo.save";
    let impact = agent.ask("impact_analysis", json!({"name": sql_save}));
    let (precise, inferred) = split_at_inferred(&impact, "Inferred (2)");
    assert!(precise.contains("0 total impacted symbols"), "{impact}");
    assert_eq!(
        inferred,
        "Inferred (2), reached through an interface or abstract class:
  depth 0  create  src/orders/orders.service.ts:17  (shop)
      via OrderRepo, implemented by SqlOrderRepo
  depth 1  create  src/orders/orders.controller.ts:11  (shop)
      calls create"
    );

    let explored = agent.ask("explore", json!({"query": "save"}));
    let (precise, inferred) = split_at_inferred(&explored, "=== Inferred (3) ===");
    assert!(precise.contains("=== Call paths ==="), "{explored}");
    assert!(
        inferred.contains(
            "  save  <- may be called by  create  (orders.service.ts:17)  \
             via OrderRepo, implemented by SqlOrderRepo\n"
        ),
        "{explored}"
    );

    let without_links = agent.ask("explore", json!({"query": "toRow"}));
    assert!(without_links.contains("toRow"), "{without_links}");
    assert!(!without_links.contains("Inferred"), "{without_links}");
}

#[tokio::test(flavor = "multi_thread")]
async fn strict_impact_moves_a_name_only_caller_to_the_inferred_section() {
    let shop = indexed_shop("inferred-strict");
    let store = shop.0.join("store.kg");
    rusqlite::Connection::open(&store)
        .expect("store")
        .execute_batch(
            "UPDATE edges SET resolution_basis = 'receiver'
                 WHERE resolution = 'exact' AND kind != 'contains';
             INSERT INTO edges
                 (id, source_id, target_id, ref_name, kind, line, resolution, resolution_basis)
             VALUES
                 ('e5', 'Service.create', 'Sql.save', 'save', 'calls', 19, 'exact', 'same_repo');",
        )
        .expect("a second call, linked by its name alone");
    let mut agent = Agent::connect(&store, &shop.0, false).await;
    let sql_save = "sql-order.repo.SqlOrderRepo.save";

    let precise = agent.ask("impact_analysis", json!({"name": sql_save}));
    assert!(precise.contains("2 total impacted symbols"), "{precise}");
    assert!(!precise.contains("Inferred"), "{precise}");

    let strict = agent.ask("impact_analysis", json!({"name": sql_save, "strict": true}));
    assert_eq!(
        strict,
        "Impact of 'sql-order.repo.SqlOrderRepo.save': 0 total impacted symbols.
(0 precise within-repo callers.)

Inferred (2), reached through an interface or abstract class:
  depth 0  create  src/orders/orders.service.ts:17  (shop)
      via OrderRepo, implemented by SqlOrderRepo
  depth 1  create  src/orders/orders.controller.ts:11  (shop)
      calls create"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn story_report_marks_steps_and_criteria_below_inferred() {
    let shop = indexed_shop("inferred-story");
    let repo_file = shop.0.join("src/orders/sql-order.repo.ts");
    let source = std::fs::read_to_string(&repo_file).expect("source");
    let encrypting = source.replace("order.total]", "encrypt(order.card)]");
    assert_ne!(encrypting, source);
    std::fs::write(&repo_file, encrypting).expect("source");
    let mut agent = Agent::connect(&shop.0.join("store.kg"), &shop.0, false).await;

    let report = agent.ask(
        "trace_flow",
        json!({
            "story": "# Take orders in bulk\n\n\
                      AC1: The trail records that the order was created.\n\
                      AC2: The card number is encrypted.\n",
            "entry": "POST /orders/bulk",
        }),
    );
    let expected_lines = [
        "  3.     create  src/orders/orders.service.ts:15",
        "  6.       save  src/orders/sql-order.repo.ts:14  \
         inferred via OrderRepo, implemented by SqlOrderRepo",
        "  7.         toRow  src/orders/sql-order.repo.ts:6  inferred",
        "  AC1 found     step 3 create  src/orders/orders.service.ts:18  \
         this.trail.record(\"order created\");",
        "  AC2 found (inferred) step 7 toRow  src/orders/sql-order.repo.ts:7  \
         return [order.id, encrypt(order.card)];",
    ];
    for expected in expected_lines {
        assert!(
            report.lines().any(|line| line == expected),
            "{expected}\nin {report}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn older_index_note_appears_once_per_answer() {
    let fixture = repo_root().join("tests/fixtures/nestjs-baseline/older-index");
    let older = TempStore::from_fixture(&fixture, "older-index", &[]);
    let mut agent = Agent::connect(&older.0.join("store.kg"), &older.0.join("project"), true).await;

    for (tool, args, notes) in [
        ("get_callers", json!({"name": "charge"}), 1),
        ("get_callers", json!({"name": "charge", "compact": true}), 1),
        (
            "get_callers",
            json!({"names": ["charge", "pay", "settle"]}),
            1,
        ),
        ("impact_analysis", json!({"name": "charge"}), 1),
        ("impact_analysis", json!({"names": ["charge", "pay"]}), 1),
        ("explore", json!({"query": "charge"}), 1),
        (
            "trace_flow",
            json!({"story": "# Create a payment", "entry": "createPayment"}),
            1,
        ),
        ("get_callers", json!({"name": "net_amount"}), 0),
        ("impact_analysis", json!({"name": "net_amount"}), 0),
    ] {
        let answer = agent.ask(tool, args.clone());
        assert_eq!(
            answer.matches(OLDER_INDEX_NOTE).count(),
            notes,
            "{tool} {args}: {answer}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn older_index_note_follows_the_files_a_story_shows() {
    let fixture = repo_root().join("tests/fixtures/nestjs-baseline/older-index");
    let older = TempStore::from_fixture(&fixture, "older-index-story", &[]);
    let store = older.0.join("store.kg");
    let renamed = rusqlite::Connection::open(&store)
        .expect("store")
        .execute(
            "UPDATE symbols SET name = 'charge' WHERE name = 'net_amount'",
            [],
        )
        .expect("a Python function named like a TypeScript method");
    assert_eq!(renamed, 1);
    let mut agent = Agent::connect(&store, &older.0.join("project"), true).await;

    let python = agent.ask(
        "trace_flow",
        json!({"story": "# Settle the payments", "entry": "settle"}),
    );
    assert!(python.contains("charge  scripts/settle.py:5"), "{python}");
    assert!(!python.contains(OLDER_INDEX_NOTE), "{python}");

    let unmatched = agent.ask(
        "trace_flow",
        json!({"story": "# Pay", "entry": "POST /payments"}),
    );
    assert!(
        unmatched.contains("No entry point matches this story."),
        "{unmatched}"
    );
    assert_eq!(
        unmatched.matches(OLDER_INDEX_NOTE).count(),
        1,
        "{unmatched}"
    );
}
